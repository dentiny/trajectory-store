use std::collections::HashSet;
use std::sync::Arc;

use anyhow::{Context, Result, anyhow};
use arrow_array::{Array, ArrayRef, RecordBatch, cast::AsArray};
use arrow_cast::{CastOptions, cast_with_options};
use arrow_json::ArrayWriter;
use arrow_schema::{DataType, FieldRef, Schema};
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

pub async fn read_atif_from_lance(dataset_uri: &str, trial_id: &str) -> Result<LoadedAtif> {
    let dataset = Dataset::open(dataset_uri)
        .await
        .with_context(|| format!("failed to open Lance dataset at {dataset_uri}"))?;

    let steps_field_id = dataset
        .schema()
        .field("steps")
        .ok_or_else(|| anyhow!("missing ATIF `steps` field in {dataset_uri}"))?
        .id;

    let available: HashSet<&str> = dataset.schema().fields.iter().map(|f| f.name.as_str()).collect();
    let cols: Vec<&str> = ["trajectory_id", "session_id", "agent", "notes", "final_metrics", "steps"]
        .into_iter()
        .filter(|c| available.contains(c))
        .collect();

    let mut scanner = dataset.scan();
    scanner.project(&cols)?.with_row_address().blob_handling(BlobHandling::BlobsDescriptions).limit(Some(1), Some(0))?;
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

    let steps_idx = schema.index_of("steps")?;
    let steps = decode_steps(
        &schema.fields()[steps_idx],
        batch.column(steps_idx).as_ref(),
        trial_id,
        steps_field_id,
        &row_address,
    )?;

    let scalar_indices: Vec<usize> = (0..batch.num_columns())
        .filter(|&i| i != steps_idx && schema.field(i).name() != ROW_ADDR)
        .collect();
    let document = if scalar_indices.is_empty() {
        json!({})
    } else {
        batch_row_to_json(&batch.project(&scalar_indices)?)?
    };

    Ok(LoadedAtif { document, row_address, steps_field_id, steps })
}

pub async fn read_raw_json_from_lance(dataset_uri: &str) -> Result<String> {
    let dataset = Dataset::open(dataset_uri)
        .await
        .with_context(|| format!("failed to open Lance dataset at {dataset_uri}"))?;
    let mut scanner = dataset.scan();
    scanner.project(&["raw_json"])?.limit(Some(1), Some(0))?;
    let batch = scanner
        .try_into_stream()
        .await?
        .try_next()
        .await?
        .ok_or_else(|| anyhow!("ATIF dataset {dataset_uri} contains no rows"))?;
    batch_row_to_json(&batch)?
        .get("raw_json")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
        .ok_or_else(|| anyhow!("`raw_json` column is missing or not a string"))
}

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
    Ok(MediaBytes { content_type: sniff_content_type(&bytes), bytes })
}

fn batch_row_to_json(batch: &RecordBatch) -> Result<Value> {
    let mut buf = Vec::new();
    let mut writer = ArrayWriter::new(&mut buf);
    writer.write(batch)?;
    writer.finish()?;
    let rows: Vec<Value> = serde_json::from_slice(&buf)?;
    rows.into_iter().next().ok_or_else(|| anyhow!("empty record batch"))
}

fn text_view(field: &FieldRef, path: &str) -> FieldRef {
    let dt = match field.data_type() {
        DataType::LargeBinary
            if matches!(path, "steps.message.text" | "steps.observation.results.content.text") =>
        {
            DataType::LargeUtf8
        }
        DataType::Struct(fields) => DataType::Struct(
            fields.iter().map(|c| text_view(c, &format!("{path}.{}", c.name()))).collect(),
        ),
        DataType::List(item) => DataType::List(text_view(item, path)),
        DataType::LargeList(item) => DataType::LargeList(text_view(item, path)),
        other => other.clone(),
    };
    Arc::new(field.as_ref().clone().with_data_type(dt))
}

fn is_blob_field(field: &FieldRef) -> bool {
    field.metadata().get("lance-encoding:blob").map(String::as_str) == Some("true")
        || matches!(field.data_type(), DataType::Struct(f) if f.len() == 2
            && f.iter().any(|c| c.name() == "position")
            && f.iter().any(|c| c.name() == "size"))
}

fn list_child(array: &dyn Array, row: usize) -> Option<ArrayRef> {
    match array.data_type() {
        DataType::List(_) => (!array.as_list::<i32>().is_null(row)).then(|| array.as_list::<i32>().value(row)),
        DataType::LargeList(_) => (!array.as_list::<i64>().is_null(row)).then(|| array.as_list::<i64>().value(row)),
        _ => None,
    }
}

fn decode_steps(
    field: &FieldRef,
    array: &dyn Array,
    trial_id: &str,
    field_id: i32,
    row_address: &str,
) -> Result<Vec<Value>> {
    let (DataType::List(item) | DataType::LargeList(item)) = field.data_type() else {
        return Err(anyhow!("ATIF `steps` column must be a list"));
    };
    let Some(values) = list_child(array, 0) else { return Ok(Vec::new()) };
    let cast_field = text_view(item, "steps");
    let values = cast_with_options(values.as_ref(), cast_field.data_type(), &CastOptions { safe: false, ..Default::default() })?;
    let ctx = MediaCtx { trial_id, field_id, row_address };
    (0..values.len())
        .map(|i| array_to_json(&cast_field, values.as_ref(), i, &mut vec![i], &ctx))
        .collect()
}

struct MediaCtx<'a> {
    trial_id: &'a str,
    field_id: i32,
    row_address: &'a str,
}

fn array_to_json(
    field: &FieldRef,
    array: &dyn Array,
    row: usize,
    path: &mut Vec<usize>,
    ctx: &MediaCtx<'_>,
) -> Result<Value> {
    if array.is_null(row) {
        return Ok(Value::Null);
    }
    if is_blob_field(field) {
        let idx = path.iter().map(ToString::to_string).collect::<Vec<_>>().join(",");
        return Ok(json!({
            "__media_url": format!("/api/trials/{}/media/{}/{}?index={idx}", ctx.trial_id, ctx.field_id, ctx.row_address)
        }));
    }
    match field.data_type() {
        DataType::Struct(children) => {
            let st = array.as_struct();
            let mut map = Map::new();
            for (i, child) in children.iter().enumerate() {
                path.push(i);
                let val = array_to_json(child, st.column(i).as_ref(), row, path, ctx)?;
                path.pop();
                map.insert(child.name().clone(), val);
            }
            Ok(Value::Object(map))
        }
        DataType::List(item) | DataType::LargeList(item) => {
            let Some(values) = list_child(array, row) else { return Ok(Value::Null) };
            let mut items = Vec::with_capacity(values.len());
            for i in 0..values.len() {
                path.push(i);
                items.push(array_to_json(item, values.as_ref(), i, path, ctx)?);
                path.pop();
            }
            Ok(Value::Array(items))
        }
        _ => {
            let schema = Arc::new(Schema::new(vec![field.as_ref().clone()]));
            let batch = RecordBatch::try_new(schema, vec![array.slice(row, 1)])?;
            Ok(batch_row_to_json(&batch)?.get(field.name()).cloned().unwrap_or(Value::Null))
        }
    }
}

fn extract_blob_bytes(array: &dyn Array, row: usize, path: &[usize]) -> Result<Vec<u8>> {
    if array.is_null(row) {
        return Err(anyhow!("media value is null"));
    }
    let Some((&step, rest)) = path.split_first() else {
        return match array.data_type() {
            DataType::Binary => Ok(array.as_binary::<i32>().value(row).to_vec()),
            DataType::LargeBinary => Ok(array.as_binary::<i64>().value(row).to_vec()),
            DataType::Struct(fields) => {
                let st = array.as_struct();
                fields
                    .iter()
                    .enumerate()
                    .find(|(_, f)| matches!(f.data_type(), DataType::Binary | DataType::LargeBinary))
                    .ok_or_else(|| anyhow!("external blob descriptor could not be materialized"))
                    .and_then(|(i, _)| extract_blob_bytes(st.column(i).as_ref(), row, &[]))
            }
            other => Err(anyhow!("expected binary blob, found {other:?}")),
        };
    };
    if let Some(values) = list_child(array, row) {
        return extract_blob_bytes(values.as_ref(), step, rest);
    }
    if matches!(array.data_type(), DataType::Struct(_)) {
        return extract_blob_bytes(array.as_struct().column(step).as_ref(), row, rest);
    }
    Err(anyhow!("cannot traverse index {step} into {:?}", array.data_type()))
}

fn sniff_content_type(b: &[u8]) -> &'static str {
    match b {
        _ if b.starts_with(b"\x89PNG\r\n\x1a\n") => "image/png",
        _ if b.starts_with(b"\xff\xd8\xff") => "image/jpeg",
        _ if b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP") => "image/webp",
        _ if b.starts_with(b"GIF8") => "image/gif",
        _ if b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WAVE") => "audio/wav",
        _ if b.starts_with(b"OggS") => "audio/ogg",
        _ if b.starts_with(b"ID3") || b.starts_with(b"\xff\xfb") => "audio/mpeg",
        _ if b.starts_with(b"<svg") => "image/svg+xml",
        _ => "application/octet-stream",
    }
}
