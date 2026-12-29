//! ClinicFlow domain: rules shared by the server, the clinic hub and the UI.
//!
//! Nothing in this crate touches the network, the disk or the clock directly: callers pass the time in.
//! That keeps the same rules usable in the cloud, on an offline hub and inside the WebAssembly UI.

pub mod attendance;
pub mod barcode;
pub mod billing;
pub mod booking;
pub mod booking_steps;
pub mod diagnosis;
pub mod dose;
pub mod encounter;
pub mod families;
pub mod fhir;
pub mod hlc;
pub mod ids;
pub mod import;
pub mod lab;
pub mod money;
pub mod numbering;
pub mod pay_first;
pub mod payroll;
pub mod pdf;
pub mod pharmacy;
pub mod prescription;
pub mod report;
pub mod roles;
pub mod share;
pub mod vitals;
pub mod whatsapp;

pub use ids::new_id;
pub use money::Paise;
