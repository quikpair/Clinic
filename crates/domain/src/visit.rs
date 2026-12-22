//! A visit (encounter) from check-in to done, and why it waits at the billing counter.

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VisitStatus {
    /// Booked, must pay before check-in.
    AwaitingPayment,
    Waiting,
    WithNurse,
    WithDoctor,
    /// Doctor tapped Finish: bill, medicines, tests.
    Finished,
    Done,
    NoShow,
    Cancelled,
}

impl VisitStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            VisitStatus::AwaitingPayment => "awaiting_payment",
            VisitStatus::Waiting => "waiting",
            VisitStatus::WithNurse => "with_nurse",
            VisitStatus::WithDoctor => "with_doctor",
            VisitStatus::Finished => "finished",
            VisitStatus::Done => "done",
            VisitStatus::NoShow => "no_show",
            VisitStatus::Cancelled => "cancelled",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "awaiting_payment" => VisitStatus::AwaitingPayment,
            "waiting" => VisitStatus::Waiting,
            "with_nurse" => VisitStatus::WithNurse,
            "with_doctor" => VisitStatus::WithDoctor,
            "finished" => VisitStatus::Finished,
            "done" => VisitStatus::Done,
            "no_show" => VisitStatus::NoShow,
            "cancelled" => VisitStatus::Cancelled,
            _ => return None,
        })
    }

    /// Steps staff may take from here.
    pub fn can_go_to(self, next: VisitStatus) -> bool {
        use VisitStatus::*;
        matches!(
            (self, next),
            (AwaitingPayment, Waiting)
                | (AwaitingPayment, Cancelled)
                | (Waiting, WithNurse)
                | (Waiting, WithDoctor)
                | (Waiting, NoShow)
                | (Waiting, Cancelled)
                | (WithNurse, Waiting)
                | (WithNurse, WithDoctor)
                | (WithDoctor, Finished)
                | (WithDoctor, Waiting)
                | (Finished, Done)
        )
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
#[error("a visit cannot go from {from:?} to {to:?}")]
pub struct BadStep {
    pub from: VisitStatus,
    pub to: VisitStatus,
}

pub fn step(from: VisitStatus, to: VisitStatus) -> Result<VisitStatus, BadStep> {
    if from.can_go_to(to) { Ok(to) } else { Err(BadStep { from, to }) }
}

/// Tags on a "Ready to bill" card (reception billing counter).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadyReason {
    DoctorFinished,
    PayBeforeTests,
    PayBeforeCheckIn,
    EarlierDue,
}

impl ReadyReason {
    pub fn label(self) -> &'static str {
        match self {
            ReadyReason::DoctorFinished => "Doctor finished",
            ReadyReason::PayBeforeTests => "Tests: pay first",
            ReadyReason::PayBeforeCheckIn => "Booked. Pay before check-in",
            ReadyReason::EarlierDue => "Earlier due",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_allowed_steps() {
        assert!(step(VisitStatus::Waiting, VisitStatus::WithDoctor).is_ok());
        assert!(step(VisitStatus::WithDoctor, VisitStatus::Finished).is_ok());
        assert!(step(VisitStatus::Done, VisitStatus::Waiting).is_err());
        for s in ["waiting", "finished", "no_show", "awaiting_payment"] {
            assert_eq!(VisitStatus::parse(s).unwrap().as_str(), s);
        }
    }
}
