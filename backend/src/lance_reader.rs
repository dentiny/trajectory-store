use std::sync::Arc;

use anyhow::{Context, Result, anyhow};
use arrow_array::{Array, RecordBatch, cast::AsArray};
use arrow_cast::{CastOptions, cast_with_options};
use arrow_json::ArrayWriter;
use arrow_schema::{DataType, FieldRef};
use futures::TryStreamExt;
use lance::Dataset;
use lance_core::{ROW_ADDR, datatypes::BlobHandling};
use serde_json::{Map, Value, json};

pub struct LoadedAtif {
    pub document: Value,
    pub row_address: String,
    pub steps_field_id: i32,
    pub steps: Vec<Value>,
}

pub struct MediaBytes {
    pub bytes: Vec<u8>,
    pub content_type: &'static str,
}

/// Read an ATIF trajectory from a Lance dataset URI (local path or S3 URI).
pub async fn read_atif_from_lance(dataset_uri: &str, trial_id: &str) -> Result<LoadedAtif> {
    let dataset = Dataset::open(dataset_uri)
        .await
        .with_context(|| format!("failed to open Lance dataset at {dataset_uri}"))?;

    let steps_field_id = dataset
        .schema()
        .field("steps")
        .ok_or_else(|| anyhow!("missing ATIF `steps` field in {dataset_uri}"))?
        .id;

    let mut scanner = dataset.scan();
    let available: std::collections::HashSet<&str> = dataset
        .schema()
        .fields
        .iter()
        .map(|f| f.name.as_str())
        .collect();
    let requested: Vec<&str> = [
        "trajectory_id",
        "session_id",
        "agent",
        "notes",
        "final_metrics",
        "steps",
    ]
    .into_iter()
    .filter(|col| available.contains(col))
    .collect();

    scanner.project(&requested)?;
    scanner.with_row_address();
    scanner.blob_handling(BlobHandling::BlobsDescriptions);
    scanner.limit(Some(1), Some(0))?;

    let batch = scanner
        .try_into_stream()
        .await?
        .try_next()
        .await?
        .ok_or_else(|| anyhow!("ATIF dataset {dataset_uri} contains no rows"))?;

    let schema = batch.schema();
    let row_address = batch
        .column(schema.index_of(ROW_ADDR)?)
        .as_primitive::<arrow_array::types::UInt64Type>()
        .value(0)
        .to_string();

    let steps_index = schema.index_of("steps")?;
    let steps = decode_steps(
        &schema.fields()[steps_index],
        batch.column(steps_index).as_ref(),
        trial_id,
        steps_field_id,
        &row_address,
    )?;

    let scalar_indices: Vec<usize> = (0..batch.num_columns())
        .filter(|&i| i != steps_index && schema.field(i).name() != ROW_ADDR)
        .collect();

    let document = if scalar_indices.is_empty() {
        json!({})
    } else {
        batch_row_to_json(&batch.project(&scalar_indices)?)?
    };

    Ok(LoadedAtif {
        document,
        row_address,
        steps_field_id,
        steps,
    })
}

/// Read the raw ATIF JSON string from a Lance dataset's `raw_json` column.
pub async fn read_raw_json_from_lance(dataset_uri: &str) -> Result<String> {
    let dataset = Dataset::open(dataset_uri)
        .await
        .with_context(|| format!("failed to open Lance dataset at {dataset_uri}"))?;

    let mut scanner = dataset.scan();
    scanner.project(&["raw_json"])?;
    scanner.limit(Some(1), Some(0))?;

    let batch = scanner
        .try_into_stream()
        .await?
        .try_next()
        .await?
        .ok_or_else(|| anyhow!("ATIF dataset {dataset_uri} contains no rows"))?;

    let row = batch_row_to_json(&batch)?;
    row.get("raw_json")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
        .ok_or_else(|| anyhow!("`raw_json` column is missing or not a string"))
}

/// Read a Lance Blob V2 media payload by field_id, row_address, and nested index path.
pub async fn read_media_from_lance(
    dataset_uri: &str,
    field_id: i32,
    row_address: u64,
    index_path: &[usize],
) -> Result<MediaBytes> {
    let dataset = Dataset::open(dataset_uri)
        .await
        .with_context(|| format!("failed to open Lance dataset at {dataset_uri}"))?;

    let field_name = dataset
        .schema()
        .field_by_id(field_id)
        .ok_or_else(|| anyhow!("unknown field_id {field_id}"))?
        .name
        .clone();

    let batch = dataset
        .take_rows(&[row_address], dataset.schema().project(&[field_name.as_str()])?)
        .await
        .context("failed to materialize row for media lookup")?;

    let bytes = extract_blob_bytes(batch.column(0).as_ref(), 0, index_path)?;
    let content_type = sniff_content_type(&bytes);
    Ok(MediaBytes {
        bytes,
        content_type,
    })
}

fn batch_row_to_json(batch: &RecordBatch) -> Result<Value> {
    let mut buf = Vec::new();
    let mut writer = ArrayWriter::new(&mut buf);
    writer.write(batch)?;
    writer.finish()?;
    let rows: Vec<Value> = serde_json::from_slice(&buf)?;
    rows.into_iter()
        .next()
        .ok_or_else(|| anyhow!("empty record batch"))
}

/// ATIF stores text fields as LargeBinary; cast them to LargeUtf8 for display.
fn text_view(field: &FieldRef, path: &str) -> FieldRef {
    let data_type = match field.data_type() {
        DataType::LargeBinary
            if matches!(
                path,
                "steps.message.text" | "steps.observation.results.content.text"
            ) =>
        {
            DataType::LargeUtf8
        }
        DataType::Struct(fields) => DataType::Struct(
            fields
                .iter()
                .map(|child| text_view(child, &format!("{path}.{}", child.name())))
                .collect(),
        ),
        DataType::List(item) => DataType::List(text_view(item, path)),
        DataType::LargeList(item) => DataType::LargeList(text_view(item, path)),
        other => other.clone(),
    };
    Arc::new(field.as_ref().clone().with_data_type(data_type))
}

fn is_blob_field(field: &FieldRef) -> bool {
    field
        .metadata()
        .get("lance-encoding:blob")
        .map(String::as_str)
        == Some("true")
        || matches!(field.data_type(), DataType::Struct(fields) if fields.len() == 2
            && fields.iter().any(|f| f.name() == "position")
            && fields.iter().any(|f| f.name() == "size"))
}

fn decode_steps(
    field: &FieldRef,
    array: &dyn Array,
    trial_id: &str,
    field_id: i32,
    row_address: &str,
) -> Result<Vec<Value>> {
    let (item_field, values) = match field.data_type() {
        DataType::List(item) => {
            let list = array.as_list::<i32>();
            if list.is_null(0) {
                return Ok(Vec::new());
            }
            (item, list.value(0))
        }
        DataType::LargeList(item) => {
            let list = array.as_list::<i64>();
            if list.is_null(0) {
                return Ok(Vec::new());
            }
            (item, list.value(0))
        }
        _ => return Err(anyhow!("ATIF `steps` column must be a list")),
    };

    let cast_field = text_view(item_field, "steps");
    let values = cast_with_options(
        values.as_ref(),
        cast_field.data_type(),
        &CastOptions {
            safe: false,
            ..Default::default()
        },
    )?;

    let mut out = Vec::with_capacity(values.len());
    for i in 0..values.len() {
        let mut path = vec![i];
        out.push(array_value_to_json(
            &cast_field,
            values.as_ref(),
            i,
            &mut path,
            trial_id,
            field_id,
            row_address,
        )?);
    }
    Ok(out)
}

fn array_value_to_json(
    field: &FieldRef,
    array: &dyn Array,
    row: usize,
    path: &mut Vec<usize>,
    trial_id: &str,
    field_id: i32,
    row_address: &str,
) -> Result<Value> {
    if array.is_null(row) {
        return Ok(Value::Null);
    }
    if is_blob_field(field) {
        let idx = path
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(",");
        return Ok(json!({
            "__media_url": format!("/api/trials/{trial_id}/media/{field_id}/{row_address}?index={idx}")
        }));
    }

    match field.data_type() {
        DataType::Struct(children) => {
            let st = array.as_struct();
            let mut map = Map::new();
            for (child_idx, child_field) in children.iter().enumerate() {
                path.push(child_idx);
                let val = array_value_to_json(
                    child_field,
                    st.column(child_idx).as_ref(),
                    row,
                    path,
                    trial_id,
                    field_id,
                    row_address,
                )?;
                path.pop();
                map.insert(child_field.name().clone(), val);
            }
            Ok(Value::Object(map))
        }
        DataType::List(item) => {
            let list = array.as_list::<i32>();
            let values = list.value(row);
            let mut items = Vec::with_capacity(values.len());
            for idx in 0..values.len() {
                path.push(idx);
                items.push(array_value_to_json(
                    item,
                    values.as_ref(),
                    idx,
                    path,
                    trial_id,
                    field_id,
                    row_address,
                )?);
                path.pop();
            }
            Ok(Value::Array(items))
        }
        DataType::LargeList(item) => {
            let list = array.as_list::<i64>();
            let values = list.value(row);
            let mut items = Vec::with_capacity(values.len());
            for idx in 0..values.len() {
                path.push(idx);
                items.push(array_value_to_json(
                    item,
                    values.as_ref(),
                    idx,
                    path,
                    trial_id,
                    field_id,
                    row_address,
                )?);
                path.pop();
            }
            Ok(Value::Array(items))
        }
        _ => {
            let single = array.slice(row, 1);
            let schema = Arc::new(arrow_schema::Schema::new(vec![field.as_ref().clone()]));
            let batch = RecordBatch::try_new(schema, vec![single])?;
            let obj = batch_row_to_json(&batch)?;
            Ok(obj.get(field.name()).cloned().unwrap_or(Value::Null))
        }
    }
}

fn extract_blob_bytes(array: &dyn Array, row: usize, path: &[usize]) -> Result<Vec<u8>> {
    if array.is_null(row) {
        return Err(anyhow!("media value is null"));
    }
    if path.is_empty() {
        return match array.data_type() {
            DataType::Binary => Ok(array.as_binary::<i32>().value(row).to_vec()),
            DataType::LargeBinary => Ok(array.as_binary::<i64>().value(row).to_vec()),
            DataType::Struct(fields) => {
                // Inline blob struct may carry a `data` / `bytes` binary child.
                let st = array.as_struct();
                for (i, f) in fields.iter().enumerate() {
                    if matches!(f.data_type(), DataType::Binary | DataType::LargeBinary) {
                        return extract_blob_bytes(st.column(i).as_ref(), row, &[]);
                    }
                }
                Err(anyhow!("external blob descriptor could not be materialized directly"))
            }
            other => Err(anyhow!("expected binary blob, found {other:?}")),
        };
    }

    let step = path[0];
    let rest = &path[1..];
    match array.data_type() {
        DataType::List(_) => {
            let list = array.as_list::<i32>();
            let values = list.value(row);
            extract_blob_bytes(values.as_ref(), step, rest)
        }
        DataType::LargeList(_) => {
            let list = array.as_list::<i64>();
            let values = list.value(row);
            extract_blob_bytes(values.as_ref(), step, rest)
        }
        DataType::Struct(_) => {
            let st = array.as_struct();
            extract_blob_bytes(st.column(step).as_ref(), row, rest)
        }
        other => Err(anyhow!("cannot traverse index {step} into {other:?}")),
    }
}

pub fn sniff_content_type(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        "image/jpeg"
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        "image/webp"
    } else if bytes.starts_with(b"GIF8") {
        "image/gif"
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WAVE") {
        "audio/wav"
    } else if bytes.starts_with(b"OggS") {
        "audio/ogg"
    } else if bytes.starts_with(b"ID3") || bytes.starts_with(b"\xff\xfb") {
        "audio/mpeg"
    } else if bytes.starts_with(b"<svg") {
        "image/svg+xml"
    } else {
        "application/octet-stream"
    }
}
