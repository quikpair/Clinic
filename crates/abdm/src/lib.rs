//! ABDM (Ayushman Bharat Digital Mission), port step 9f. ClinicFlow is a Health Information Provider: finished visits
//! are offered to the patient's ABHA, and a visit's record is sent, encrypted for whoever asks, only on a consent the
//! patient gave. Checked against a stand-in gateway and published examples; not yet against ABDM's own sandbox.

pub mod crypto;
pub mod gateway;
pub mod service;
pub mod token;

pub use gateway::{Fake, Gateway, Http};
pub use service::Abdm;
