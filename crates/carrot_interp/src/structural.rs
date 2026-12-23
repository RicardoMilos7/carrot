//! Cloning, comparing, and hashing a value the way compiled code does: field by field, except where a type implements
//! `Clone`, `Eq`, `Ord`, or `Hash` by hand, whose method runs instead (`spec/derives.md`, issues #918 and #1191).

use crate::interp::{Interp, R, Slot};
use crate::prims::{FNV_OFFSET, hash, list_elem, map_parts, mix, shallow, value_cmp, value_eq};
use crate::value::{Place, Value};
use carrot_diag::Span;
use carrot_tir::{Derives, FuncId, Ty};
use std::cmp::Ordering;
use std::collections::HashSet;

impl<'p> Interp<'p, '_> {
    fn derives(&self, ty: &Ty) -> Option<&'p Derives> {
        let p = self.p;
        match ty {
            // The interpreter models these containers, so it never runs the methods `std` writes for them.
            Ty::Struct(_) if list_elem(p, ty).is_some() || map_parts(p, ty).is_some() => None,
            Ty::Struct(a) => Some(&p.structs[a.id].derives),
            Ty::Enum(a) => Some(&p.enums[a.id].derives),
            _ => None,
        }
    }

    /// The method `pick` chooses, when the program wrote it. A type of `std` is modeled or compared by its fields.
    fn by_hand(&self, ty: &Ty, pick: impl Fn(&Derives) -> Option<FuncId>) -> Option<FuncId> {
        pick(self.derives(ty)?).filter(|f| !self.p.functions[f.0].name.starts_with("std."))
    }

    /// Whether a value of `ty` can hold a value whose type has one of the four methods written by hand. When it
    /// cannot, the plain structural functions give the same answer and need no types.
    pub(crate) fn has_by_hand(&mut self, ty: &Ty) -> bool {
        if let Some(&known) = self.by_hand_cache.get(ty) {
            return known;
        }
        let mut seen = HashSet::new();
        let mut left = vec![ty.clone()];
        let mut found = false;
        while let Some(t) = left.pop() {
            if !seen.insert(t.clone()) {
                continue;
            }
            if self.by_hand(&t, |d| d.clone_method.or(d.eq_method).or(d.lt_method).or(d.hash_method)).is_some() {
                found = true;
                break;
            }
            left.extend(self.parts(&t));
        }
        self.by_hand_cache.insert(ty.clone(), found);
        found
    }

    /// The types of the values a value of `ty` holds directly.
    fn parts(&self, ty: &Ty) -> Vec<Ty> {
        let p = self.p;
        if let Some(t) = list_elem(p, ty) {
            return vec![t];
        }
        if let Some((k, v)) = map_parts(p, ty) {
            return vec![k, v];
        }
        match ty {
            Ty::Tuple(ts) => ts.clone(),
            Ty::Struct(a) => p.structs[a.id].fields.iter().map(|f| f.ty.clone()).collect(),
            Ty::Enum(a) => p.enums[a.id].variants.iter().flat_map(|v| &v.fields).map(|f| f.ty.clone()).collect(),
            Ty::Array(t, _) | Ty::Slice(t) | Ty::Heap(t, _) => vec![(**t).clone()],
            Ty::Ref { inner, .. } => vec![(**inner).clone()],
            _ => Vec::new(),
        }
    }

    /// The types of the fields of `v`, a tuple, struct, or enum value of type `ty`.
    fn field_types(&self, v: &Value, ty: &Ty) -> Vec<Ty> {
        match (ty, v) {
            (Ty::Enum(a), Value::Variant(i, _)) => {
                self.p.enums[a.id].variants[*i].fields.iter().map(|f| f.ty.clone()).collect()
            }
            _ => self.parts(ty),
        }
    }

    /// The element type of a list, an array, or a slice.
    fn element(&self, ty: &Ty) -> Option<Ty> {
        match ty {
            Ty::Array(t, _) | Ty::Slice(t) => Some((**t).clone()),
            _ => list_elem(self.p, ty),
        }
    }

    /// Calls a method that only reads its arguments, such as `eq`, with copies of them.
    fn call_reading(&mut self, f: FuncId, args: Vec<Value>, span: Span) -> R<Value> {
        self.ran.insert(f.0);
        let func = &self.p.functions[f.0];
        let mut slots: Vec<Slot> = func.locals.iter().map(|_| Slot::Val(Value::Moved)).collect();
        for (param, v) in func.params.iter().zip(args) {
            let v = if func.locals[param.0].ref_param { Value::Borrow(Box::new(v)) } else { v };
            slots[param.0] = Slot::Val(v);
        }
        Ok(self.run(&func.name, func.locals.as_slice(), &func.body, slots, span)?.0)
    }

    /// `v.clone()`.
    pub(crate) fn clone_value(&mut self, v: &Value, ty: &Ty, span: Span) -> R<Value> {
        let v = shallow(v);
        if !self.has_by_hand(ty) {
            return Ok(v.clone());
        }
        if let Some(f) = self.by_hand(ty, |d| d.clone_method) {
            return self.call_reading(f, vec![v.clone()], span);
        }
        // Copying a `Copy` value copies its bits, whatever its fields' `clone` does; a view stays the same view.
        if self.is_copy(ty) {
            return Ok(v.clone());
        }
        Ok(match (ty, v) {
            (Ty::Heap(inner, _), Value::Heap(x)) => Value::Heap(Box::new(self.clone_value(x, inner, span)?)),
            (_, Value::Tuple(fs)) => Value::Tuple(self.clone_each(fs, &self.field_types(v, ty), span)?),
            (_, Value::Variant(i, fs)) => Value::Variant(*i, self.clone_each(fs, &self.field_types(v, ty), span)?),
            (_, Value::List(xs)) => Value::List(self.clone_elements(xs, ty, span)?),
            (_, Value::Array(xs)) => Value::Array(self.clone_elements(xs, ty, span)?),
            (_, Value::Map(pairs)) => {
                let Some((kt, vt)) = map_parts(self.p, ty) else { return Ok(v.clone()) };
                let mut out = Vec::with_capacity(pairs.len());
                for (k, x) in pairs {
                    out.push((self.clone_value(k, &kt, span)?, self.clone_value(x, &vt, span)?));
                }
                Value::Map(out)
            }
            _ => v.clone(),
        })
    }

    fn clone_each(&mut self, values: &[Value], tys: &[Ty], span: Span) -> R<Vec<Value>> {
        values.iter().zip(tys).map(|(v, t)| self.clone_value(v, t, span)).collect()
    }

    /// Clones of the elements of a list, array, or slice of type `ty`.
    pub(crate) fn clone_elements(&mut self, values: &[Value], ty: &Ty, span: Span) -> R<Vec<Value>> {
        match self.element(ty) {
            Some(t) if self.has_by_hand(&t) => values.iter().map(|v| self.clone_value(v, &t, span)).collect(),
            _ => Ok(values.to_vec()),
        }
    }

    /// `a == b`.
    pub(crate) fn eq_values(&mut self, a: &Value, b: &Value, ty: &Ty, span: Span) -> R<bool> {
        let (a, b) = (shallow(a), shallow(b));
        if !self.has_by_hand(ty) {
            return Ok(value_eq(a, b));
        }
        if let Ty::Ref { inner, .. } = ty {
            return self.eq_values(a, b, inner, span);
        }
        if let Some(f) = self.by_hand(ty, |d| d.eq_method) {
            return Ok(self.call_reading(f, vec![a.clone(), b.clone()], span)?.bool());
        }
        // A type with only a hand-written `Ord` is equal when neither value is less.
        if self.derives(ty).is_some_and(|d| !d.eq) && self.by_hand(ty, |d| d.lt_method).is_some() {
            return Ok(self.cmp_values(a, b, ty, span)? == Ordering::Equal);
        }
        match (a, b) {
            (Value::Heap(x), Value::Heap(y)) => match ty {
                Ty::Heap(inner, _) => self.eq_values(x, y, inner, span),
                _ => Ok(value_eq(x, y)),
            },
            (Value::Variant(i, _), Value::Variant(j, _)) if i != j => Ok(false),
            (Value::Tuple(x), Value::Tuple(y)) | (Value::Variant(_, x), Value::Variant(_, y)) => {
                // Every field is compared, as compiled code does: it does not stop at the first difference.
                let mut same = true;
                for ((x, y), t) in x.iter().zip(y).zip(self.field_types(a, ty)) {
                    same &= self.eq_values(x, y, &t, span)?;
                }
                Ok(same)
            }
            (Value::Map(x), Value::Map(y)) => {
                let Some((kt, vt)) = map_parts(self.p, ty) else { return Ok(value_eq(a, b)) };
                if x.len() != y.len() {
                    return Ok(false);
                }
                for (k, v) in x {
                    let Some(i) = self.position(y, k, &kt, span)? else { return Ok(false) };
                    if !self.eq_values(v, &y[i].1, &vt, span)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            (
                Value::Array(_) | Value::List(_) | Value::Slice(..),
                Value::Array(_) | Value::List(_) | Value::Slice(..),
            ) => {
                let Some(t) = self.element(ty) else { return Ok(value_eq(a, b)) };
                if a.elems().len() != b.elems().len() {
                    return Ok(false);
                }
                for (x, y) in a.elems().iter().zip(b.elems()) {
                    if !self.eq_values(x, y, &t, span)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            _ => Ok(value_eq(a, b)),
        }
    }

    /// How `a` and `b` order.
    pub(crate) fn cmp_values(&mut self, a: &Value, b: &Value, ty: &Ty, span: Span) -> R<Ordering> {
        let (a, b) = (shallow(a), shallow(b));
        if !self.has_by_hand(ty) {
            return Ok(value_cmp(self.p, a, b, ty));
        }
        if let Ty::Ref { inner, .. } = ty {
            return self.cmp_values(a, b, inner, span);
        }
        if let Some(f) = self.by_hand(ty, |d| d.lt_method) {
            let less = self.call_reading(f, vec![a.clone(), b.clone()], span)?.bool();
            let greater = self.call_reading(f, vec![b.clone(), a.clone()], span)?.bool();
            return Ok(match (less, greater) {
                (true, _) => Ordering::Less,
                (_, true) => Ordering::Greater,
                _ => Ordering::Equal,
            });
        }
        let (x, y, tys): (&[Value], &[Value], Vec<Ty>) = match (a, b) {
            (Value::Variant(i, _), Value::Variant(j, _)) if i != j => return Ok(i.cmp(j)),
            (Value::Tuple(x), Value::Tuple(y)) | (Value::Variant(_, x), Value::Variant(_, y)) => {
                (x, y, self.field_types(a, ty))
            }
            (
                Value::Array(_) | Value::List(_) | Value::Slice(..),
                Value::Array(_) | Value::List(_) | Value::Slice(..),
            ) => match self.element(ty) {
                Some(t) => (a.elems(), b.elems(), vec![t; a.elems().len()]),
                None => return Ok(Ordering::Equal),
            },
            _ => return Ok(value_cmp(self.p, a, b, ty)),
        };
        for ((x, y), t) in x.iter().zip(y).zip(&tys) {
            let order = self.cmp_values(x, y, t, span)?;
            if order != Ordering::Equal {
                return Ok(order);
            }
        }
        Ok(x.len().cmp(&y.len()))
    }

    /// `v.hash_from(state)`.
    pub(crate) fn hash_value(&mut self, v: &Value, ty: &Ty, state: u64, span: Span) -> R<u64> {
        let v = shallow(v);
        if !self.has_by_hand(ty) {
            return Ok(hash(self.p, v, ty, state));
        }
        if let Some(f) = self.by_hand(ty, |d| d.hash_method) {
            return Ok(self.call_reading(f, vec![v.clone(), Value::Int(i128::from(state))], span)?.int() as u64);
        }
        let mut state = state;
        match v {
            Value::Map(entries) => {
                let Some((kt, vt)) = map_parts(self.p, ty) else { return Ok(hash(self.p, v, ty, state)) };
                state = mix(state, entries.len() as u64);
                for (k, x) in entries {
                    let key = self.hash_value(k, &kt, FNV_OFFSET, span)?;
                    state ^= self.hash_value(x, &vt, key, span)?;
                }
            }
            Value::Tuple(fs) | Value::Variant(_, fs) => {
                if let Value::Variant(i, _) = v {
                    state = mix(state, *i as u64);
                }
                for (f, t) in fs.iter().zip(self.field_types(v, ty)) {
                    state = self.hash_value(f, &t, state, span)?;
                }
            }
            Value::Array(_) | Value::List(_) => {
                let Some(t) = self.element(ty) else { return Ok(hash(self.p, v, ty, state)) };
                if matches!(v, Value::List(_)) {
                    state = mix(state, v.elems().len() as u64);
                }
                for x in v.elems() {
                    state = self.hash_value(x, &t, state, span)?;
                }
            }
            _ => return Ok(hash(self.p, v, ty, state)),
        }
        Ok(state)
    }

    /// The index of the entry of `entries` whose key equals `key`, of type `ty`.
    pub(crate) fn position(
        &mut self,
        entries: &[(Value, Value)],
        key: &Value,
        ty: &Ty,
        span: Span,
    ) -> R<Option<usize>> {
        for (i, (k, _)) in entries.iter().enumerate() {
            if self.eq_values(k, key, ty, span)? {
                return Ok(Some(i));
            }
        }
        Ok(None)
    }

    /// The same for the map at `place`. The keys are copied out only when comparing them runs the program's code,
    /// which needs the interpreter while the map is borrowed.
    pub(crate) fn position_at(&mut self, place: &Place, key: &Value, ty: &Ty, span: Span) -> R<Option<usize>> {
        let by_hand = self.has_by_hand(ty);
        let entries = match shallow(self.place_mut(place, span)?) {
            Value::Map(entries) if !by_hand => return Ok(entries.iter().position(|(k, _)| value_eq(k, key))),
            Value::Map(entries) => entries.clone(),
            _ => return Ok(None),
        };
        self.position(&entries, key, ty, span)
    }

    /// `values` in order, equal ones in the order they had. A merge sort, because the program's `lt` can fail and
    /// need not be consistent, which `slice::sort_by` does not allow.
    pub(crate) fn sorted(&mut self, mut values: Vec<Value>, ty: &Ty, span: Span) -> R<Vec<Value>> {
        if !self.has_by_hand(ty) {
            let p = self.p;
            values.sort_by(|x, y| value_cmp(p, x, y, ty));
            return Ok(values);
        }
        if values.len() < 2 {
            return Ok(values);
        }
        let right = values.split_off(values.len() / 2);
        let mut left = self.sorted(values, ty, span)?.into_iter().peekable();
        let mut right = self.sorted(right, ty, span)?.into_iter().peekable();
        let mut out = Vec::with_capacity(left.len() + right.len());
        while let (Some(a), Some(b)) = (left.peek(), right.peek()) {
            let next = if self.cmp_values(b, a, ty, span)? == Ordering::Less { right.next() } else { left.next() };
            out.extend(next);
        }
        out.extend(left);
        out.extend(right);
        Ok(out)
    }
}
