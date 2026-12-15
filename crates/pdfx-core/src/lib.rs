//! Offline PDF extraction core. Nothing in this crate opens a network connection.
pub mod engine;
pub mod export;
pub mod images;
pub mod layout;
pub mod model;
pub mod objects;
pub mod ocr;
pub mod pdf;
pub mod sanitize;
pub mod selftest;
pub mod tables;
pub mod worker;
pub mod watermark;
