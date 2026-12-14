pub mod catalog;
pub mod config;
pub mod demo;
#[cfg(feature = "embed-frontend")]
mod embedded;
pub mod lance_reader;
pub mod models;
pub mod routes;
pub mod server;

pub use server::{
    FRONTEND_DIST_REL, build_router, discover_static_dir, serve, serve_with_shutdown,
};
