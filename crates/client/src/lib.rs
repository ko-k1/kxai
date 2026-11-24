mod connection;

pub mod client;
pub mod discovery;
pub mod error;
pub mod remotes;
pub mod socket;
pub mod subscription;

pub use client::DaemonClient;
pub use error::{ClientError, ProtocolViolation};
pub use koteli_protocol::DaemonEndpoint;
pub use subscription::{EventStream, SubscriptionCheckpoint};
