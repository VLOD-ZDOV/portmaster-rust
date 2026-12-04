pub mod doq;
pub mod https;
pub mod plain;
pub mod tcp;

pub use doq::DoqResolver;
pub use https::HttpsResolver;
pub use plain::PlainResolver;
pub use tcp::TcpResolver;
