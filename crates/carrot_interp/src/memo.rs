//! Optional incremental queries at the interpreter boundary. This crate owns execution and purity;
//! the front end owns dependency fingerprinting, bounded storage, and persistence.

use crate::Value;
use carrot_tir::{Expr, Local, Program};
use std::collections::{BTreeMap, BTreeSet};

/// Stable site within one unchanged declaration context: (constant / function / closure, id,
/// ordinal of the condition in the selected branches). The typed expression is still validated.
pub type EvalSite = (u8, usize, usize);

/// Bounded, pointer-free CTFE values. Never captures a frame place, view backing store,
/// vtable, closure, iterator, heap identity or unfinished execution. Collection order and
/// float bits are part of the representation. A refused value takes the interpreter path.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Owned(Vec<u8>);

const MAX_SIZE: usize = 16 * 1024;
const MAX_NODES: usize = 1024;
const MAX_DEPTH: u8 = 16;

impl Owned {
    pub fn from_value(v: &Value) -> Option<Self> {
        fn push(out: &mut Vec<u8>, bytes: &[u8]) -> Option<()> {
            if bytes.len() > MAX_SIZE.checked_sub(out.len())? {
                return None;
            }
            out.extend_from_slice(bytes);
            Some(())
        }
        fn sized(out: &mut Vec<u8>, size: usize) -> Option<()> {
            push(out, &u32::try_from(size).ok()?.to_le_bytes())
        }
        fn encode(v: &Value, out: &mut Vec<u8>, nodes: &mut usize, depth: u8) -> Option<()> {
            if depth > MAX_DEPTH || *nodes == MAX_NODES {
                return None;
            }
            *nodes += 1;
            let tag = match v {
                Value::Unit => 0,
                Value::Bool(false) => 1,
                Value::Bool(true) => 2,
                Value::Char(_) => 3,
                Value::Int(_) => 4,
                Value::Float(_) => 5,
                Value::Str(_) => 6,
                Value::String(_) => 7,
                Value::Tuple(_) => 8,
                Value::Array(_) => 9,
                Value::List(_) => 10,
                Value::Variant(..) => 11,
                Value::Map(_) => 12,
                _ => return None,
            };
            push(out, &[tag])?;
            match v {
                Value::Unit | Value::Bool(_) => Some(()),
                Value::Char(c) => push(out, &(*c as u32).to_le_bytes()),
                Value::Int(i) => push(out, &i.to_le_bytes()),
                Value::Float(f) => push(out, &f.to_bits().to_le_bytes()),
                Value::Str(b) => {
                    sized(out, b.len())?;
                    push(out, b)
                }
                Value::String(b) => {
                    sized(out, b.len())?;
                    push(out, b)
                }
                Value::Variant(_, elems) | Value::Tuple(elems) | Value::Array(elems) | Value::List(elems) => {
                    if let Value::Variant(id, _) = v {
                        sized(out, *id)?;
                    }
                    sized(out, elems.len())?;
                    for e in elems {
                        encode(e, out, nodes, depth + 1)?;
                    }
                    Some(())
                }
                Value::Map(pairs) => {
                    sized(out, pairs.len())?;
                    for (k, v) in pairs {
                        encode(k, out, nodes, depth + 1)?;
                        encode(v, out, nodes, depth + 1)?;
                    }
                    Some(())
                }
                _ => None,
            }
        }
        let mut bytes = Vec::new();
        encode(v, &mut bytes, &mut 0, 0)?;
        Some(Self(bytes))
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.len() > MAX_SIZE {
            return None;
        }
        let val = Self(bytes.to_vec());
        val.value()?;
        Some(val)
    }

    pub fn value(&self) -> Option<Value> {
        fn take<'a>(input: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
            let (part, rest) = input.split_at_checked(n)?;
            *input = rest;
            Some(part)
        }
        fn len(input: &mut &[u8]) -> Option<usize> {
            Some(u32::from_le_bytes(take(input, 4)?.try_into().ok()?) as usize)
        }
        fn decode(input: &mut &[u8], nodes: &mut usize, depth: u8) -> Option<Value> {
            if depth > MAX_DEPTH || *nodes == MAX_NODES {
                return None;
            }
            *nodes += 1;
            let tag = take(input, 1)?[0];
            Some(match tag {
                0 => Value::Unit,
                1 => Value::Bool(false),
                2 => Value::Bool(true),
                3 => Value::Char(char::from_u32(u32::from_le_bytes(take(input, 4)?.try_into().ok()?))?),
                4 => Value::Int(i128::from_le_bytes(take(input, 16)?.try_into().ok()?)),
                5 => Value::Float(f64::from_bits(u64::from_le_bytes(take(input, 8)?.try_into().ok()?))),
                6 | 7 => {
                    let n = len(input)?;
                    let bytes = take(input, n)?;
                    if tag == 6 { Value::Str(bytes.into()) } else { Value::String(bytes.to_vec()) }
                }
                8..=12 => {
                    let variant = if tag == 11 { len(input)? } else { 0 };
                    let n = len(input)?;
                    let required = if tag == 12 { n.checked_mul(2)? } else { n };
                    if required > MAX_NODES - *nodes || required > input.len() {
                        return None;
                    }
                    if tag == 12 {
                        let mut pairs = Vec::with_capacity(n);
                        for _ in 0..n {
                            pairs.push((decode(input, nodes, depth + 1)?, decode(input, nodes, depth + 1)?));
                        }
                        Value::Map(pairs)
                    } else {
                        let mut values = Vec::with_capacity(n);
                        for _ in 0..n {
                            values.push(decode(input, nodes, depth + 1)?);
                        }
                        match tag {
                            8 => Value::Tuple(values),
                            9 => Value::Array(values),
                            10 => Value::List(values),
                            _ => Value::Variant(variant, values),
                        }
                    }
                }
                _ => return None,
            })
        }
        let mut input = self.as_bytes();
        let value = decode(&mut input, &mut 0, 0)?;
        input.is_empty().then_some(value)
    }
}

pub struct EvalInput<'a> {
    pub program: &'a Program,
    pub site: EvalSite,
    pub expr: &'a Expr,
    pub locals: &'a [Local],
}

/// The state seen at the start of the root. A not-yet-evaluated initializer and an already
/// materialized one may cost different numbers of interpreter steps, even if they yield equal values.
pub enum InputState {
    Pending,
    Done(Owned),
}

/// Inputs and side effects of one successful, complete interpretation. The cache may replay them
/// together or not at all. No live frame, capture, or intermediate expression survives the run.
#[derive(Default)]
pub struct Trace {
    pub reads: BTreeMap<usize, Owned>,
    pub initialized: BTreeMap<usize, Owned>,
    pub closures: BTreeSet<usize>,
    bytes: usize,
}

pub const MAX_INPUTS: usize = 256;
pub const MAX_TRACE_BYTES: usize = 32 * 1024;

impl Trace {
    pub(crate) fn record_value(&mut self, id: usize, v: &Value, initialized: bool) -> Option<()> {
        // Repeated reads of a value we initialized are effects, never external inputs.
        if self.reads.contains_key(&id) || self.initialized.contains_key(&id) {
            return Some(());
        }
        if self.reads.len() + self.initialized.len() == MAX_INPUTS {
            return None;
        }
        let value = Owned::from_value(v)?;
        self.bytes = self.bytes.checked_add(value.as_bytes().len())?;
        if self.bytes > MAX_TRACE_BYTES {
            return None;
        }
        (if initialized { &mut self.initialized } else { &mut self.reads }).insert(id, value);
        Some(())
    }

    pub(crate) fn record_closure(&mut self, index: usize) -> Option<()> {
        if self.closures.len() >= MAX_INPUTS && !self.closures.contains(&index) {
            return None;
        }
        self.closures.insert(index);
        Some(())
    }
}

/// A whole-root replay: restore its lazy constant writes and function reachability together with
/// its final value. A failed validation never changes the interpreter's execution state.
pub struct Replay {
    pub value: Value,
    pub ran: Vec<usize>,
    pub initialized: Vec<(usize, Value)>,
}

pub trait EvalMemo {
    fn lookup(&mut self, input: &EvalInput<'_>, state: &dyn Fn(usize) -> Option<InputState>) -> Option<Replay>;
    fn remember(&mut self, input: &EvalInput<'_>, value: Owned, ran: &BTreeSet<usize>, trace: Trace);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_aggregates_preserve_variant_order_byte_content_and_float_payloads() {
        let v = Value::Map(vec![
            (Value::str("β"), Value::Variant(7, vec![Value::Tuple(vec![Value::Bool(true), Value::Int(i128::MIN)])])),
            (
                Value::String(vec![0, 255]),
                Value::List(vec![
                    Value::Float(-0.0),
                    Value::Float(f64::from_bits(0x7ff8_0000_0000_01cb)),
                    Value::Array(vec![Value::Char('λ'), Value::Unit]),
                ]),
            ),
        ]);
        let original = Owned::from_value(&v).unwrap();
        let recovered = Owned::from_bytes(original.as_bytes()).unwrap().value().unwrap();
        assert_eq!(Owned::from_value(&recovered).unwrap(), original);
        let Value::Map(mut pairs) = recovered else { panic!("map lost") };
        pairs.swap(0, 1);
        assert_ne!(Owned::from_value(&Value::Map(pairs)).unwrap(), original);
    }

    #[test]
    fn trace_keeps_read_and_write_origins_distinct_and_bounds_all_inputs() {
        let mut trace = Trace::default();
        for id in 0..MAX_INPUTS {
            trace.record_value(id, &Value::Int(id as i128), id % 2 == 0).unwrap();
        }
        let bytes = trace.bytes;
        for id in 0..MAX_INPUTS {
            trace.record_value(id, &Value::Int(id as i128), false).unwrap();
            assert_eq!(trace.initialized.contains_key(&id), id % 2 == 0);
            assert_eq!(trace.reads.contains_key(&id), id % 2 != 0);
            assert_eq!(trace.bytes, bytes);
            trace.record_closure(id).unwrap();
        }
        assert!(trace.record_value(MAX_INPUTS, &Value::Unit, true).is_none());
        assert!(trace.record_closure(MAX_INPUTS).is_none());
        assert!(trace.record_closure(0).is_some());
        // Reads and lazy results draw from the same byte allowance.
        let mut trace = Trace::default();
        let data = Value::String(vec![0; MAX_SIZE - 5]);
        trace.record_value(0, &data, false).unwrap();
        trace.record_value(1, &data, true).unwrap();
        assert_eq!(trace.bytes, MAX_TRACE_BYTES);
        assert!(trace.record_value(2, &Value::Unit, true).is_none());
    }

    #[test]
    fn pointer_deep_large_truncated_and_noncanonical_values_are_rejected() {
        for v in [
            Value::Moved,
            Value::Heap(Box::new(Value::Unit)),
            Value::Borrow(Box::new(Value::Unit)),
            Value::Closure(0, vec![]),
            Value::List(vec![Value::Unit; MAX_NODES]),
            Value::String(vec![0; MAX_SIZE]),
        ] {
            assert!(Owned::from_value(&v).is_none());
        }
        let mut deep = Value::Int(1);
        for _ in 0..MAX_DEPTH + 1 {
            deep = Value::Array(vec![deep]);
        }
        assert!(Owned::from_value(&deep).is_none());
        for malformed in
            [&[255][..], &[0, 1], &[4, 0], &[3, 0, 216, 0, 0], &[10, 255, 255, 255, 255], &[12, 1, 0, 0, 0, 2]]
        {
            assert!(Owned::from_bytes(malformed).is_none());
        }
    }
}
