//! Core protocol codecs, stream utilities, and hardware backends for X-CAN.

pub mod backend;
pub mod can_test;
pub mod capture;
pub mod error;
pub mod maintenance;
pub mod protocol;
pub mod session;
pub mod stream;
pub mod transport;
pub mod types;

pub use error::{Result, XcanError};
pub use transport::{BulkTransport, CanBus, ControlTransport, DeviceDiscovery};
pub use types::*;
