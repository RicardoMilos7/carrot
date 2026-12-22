//! Optional incremental queries at the interpreter boundary. This crate owns execution and purity;
//! the front end owns dependency fingerprinting, bounded storage, and persistence.

use crate::Value;
use carrot_tir::{Expr, Local, Program};
use std::collections::{BTreeMap, BTreeSet};

/// Stable site within one unchanged declaration context: (constant / function / closure, id,
/// ordinal of the condition in the selected branches). The typed expression is still validated.
pub type EvalSite = (u8, usize, usize);

/// A result safe to copy between evaluations: tag and exact bits (including floating-point negative zero).
/// No frame places, aggregate IDs or allocations cross this interface.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Scalar(u8, u128);

impl Scalar {
    pub fn from_value(v: &Value) -> Option<Self> {
        Some(match v {
            Value::Unit => Self(0, 0),
            Value::Bool(v) => Self(1, u128::from(*v)),
            Value::Char(v) => Self(2, u128::from(*v as u32)),
            Value::Int(v) => Self(3, *v as u128),
            Value::Float(v) => Self(4, u128::from(v.to_bits())),
            _ => return None,
        })
    }

    pub fn bits(self) -> (u8, u128) {
        (self.0, self.1)
    }

    pub fn from_bits((t, b): (u8, u128)) -> Option<Self> {
        match t {
            0 if b == 0 => Some(Self(t, b)),
            1 if b < 2 => Some(Self(t, b)),
            2 if u32::try_from(b).ok().and_then(char::from_u32).is_some() => Some(Self(t, b)),
            3 => Some(Self(t, b)),
            4 if b <= u128::from(u64::MAX) => Some(Self(t, b)),
            _ => None,
        }
    }

    pub(crate) fn value(self) -> Value {
        match self.0 {
            0 => Value::Unit,
            1 => Value::Bool(self.1 == 1),
            2 => Value::Char(char::from_u32(self.1 as u32).expect("validated scalar")),
            3 => Value::Int(self.1 as i128),
            4 => Value::Float(f64::from_bits(self.1 as u64)),
            _ => unreachable!("validated scalar"),
        }
    }
}

pub struct EvalInput<'a> {
    pub program: &'a Program,
    pub site: EvalSite,
    pub expr: &'a Expr,
    pub locals: &'a [Local],
}

/// A hit is valid only for the same query input and for identical already-evaluated reads.
/// `ran` is part of the observable program and must be restored on a hit.
pub trait EvalMemo {
    fn lookup(&mut self, input: &EvalInput<'_>, read: &dyn Fn(usize) -> Option<Scalar>)
    -> Option<(Scalar, Vec<usize>)>;
    fn remember(&mut self, input: &EvalInput<'_>, value: Scalar, ran: &BTreeSet<usize>, reads: BTreeMap<usize, Scalar>);
}
