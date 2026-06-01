pub mod client;
pub mod discovery;
pub mod error;
pub mod transport;

pub use client::{DaemonClient, EventStream};
pub use error::ClientError;
pub use kxai_shared::protocol::DaemonInfo;
