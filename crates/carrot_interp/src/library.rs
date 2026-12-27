//! The constants of a chain of libraries, evaluated once for all their programs (`spec/ctlib.md`, CL14).

use crate::Options;
use crate::interp::ConstState;
use crate::value::Value;
use carrot_tir::{LibraryLayer, Program};
use std::collections::{BTreeMap, BTreeSet};

/// The values of the constants of the libraries of one program, for the program of the library after them.
#[derive(Default)]
pub struct Evaluated {
    options: Option<Options>,
    /// The libraries of the program they are from. One whose chain starts with the same ones has the same constants
    /// and library functions under the same ids.
    layers: Vec<LibraryLayer>,
    /// Per constant, its value and the functions that evaluating it ran.
    values: BTreeMap<usize, (Value, Vec<usize>)>,
}

impl Evaluated {
    /// How many constants it has a value for.
    pub fn len(&self) -> usize {
        self.values.len()
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// Gives `consts` the values that hold in `program`, and adds what evaluating them ran to `ran`. Returns that per
    /// constant.
    pub(crate) fn restore(
        &mut self,
        program: &Program,
        options: Options,
        consts: &mut [ConstState],
        ran: &mut BTreeSet<usize>,
    ) -> BTreeMap<usize, Vec<usize>> {
        let earlier = std::mem::take(self);
        let same = earlier.options == Some(options)
            && program.precompiled.as_ref().is_some_and(|p| p.layers.starts_with(&earlier.layers));
        let mut runs = BTreeMap::new();
        if same {
            for (id, (value, functions)) in earlier.values {
                if !program.extra_consts.get(id).copied().unwrap_or(false) {
                    consts[id] = ConstState::Done(value);
                    ran.extend(&functions);
                    runs.insert(id, functions);
                }
            }
        }
        runs
    }

    /// Keeps what holds in the next library's program too: the values of the libraries' constants that only ran
    /// functions of the libraries, whose ids stay. A constant's value is data (CE3), so it names nothing of a program.
    pub(crate) fn keep(
        &mut self,
        program: &Program,
        options: Options,
        consts: Vec<ConstState>,
        mut runs: BTreeMap<usize, Vec<usize>>,
    ) {
        let Some(libraries) = &program.precompiled else { return };
        self.options = Some(options);
        self.layers = libraries.layers.clone();
        for (id, state) in consts.into_iter().enumerate().take(libraries.consts) {
            if let ConstState::Done(value) = state
                && let Some(functions) = runs.remove(&id)
                && functions.iter().all(|&f| libraries.owner(f).is_some())
            {
                self.values.insert(id, (value, functions));
            }
        }
    }
}
