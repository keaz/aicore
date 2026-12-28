//! Values with one owner in a `Map`, such as `Map[String, Map[String, Int]]`.
//!
//! The map owns its values. `m["a"]` and `map.get(m, "a")` give a name for a value, as
//! `v[0]` does for a `Vec`, and the views in [`Flow`] say that `m` is its owner. A `Vec`
//! gets another element only when the program assigns to it, and there each name ends. A
//! map also changes in a call whose result nobody uses: `map.remove(m, "a")`. So a call
//! that changes a map ends the names of its values as well (`E1277`).

use super::*;

impl Walker<'_, '_> {
    /// The call changes maps in its arguments, see `changes.rs`. A value that such a map
    /// owned can be gone after it.
    pub(super) fn lose_names_in_changed_maps(
        &mut self,
        callee: &Callee,
        operands: &[&ir::Expr],
        flows: &[Flow],
        types: &[String],
        span: Span,
    ) {
        if self.state.unreachable {
            return;
        }
        for (index, paths) in &callee.summary.changes {
            let (Some(flow), Some(ty)) = (flows.get(*index), types.get(*index)) else {
                continue;
            };
            let mut values = BTreeSet::new();
            self.collect_map_values(ty, false, &mut values);
            if values.is_empty() {
                continue;
            }
            let mut places: BTreeSet<Place> = flow.places.keys().cloned().collect();
            places.extend(self.place_of(operands[*index]));
            let mut owners: BTreeSet<Owner> = flow.views.keys().cloned().collect();
            for place in places {
                for path in paths {
                    let part = self.part_of(&place, path);
                    owners.extend(self.owners_of(&part));
                    owners.extend(self.reached(&part).0.into_iter().map(Owner::Place));
                }
            }
            for owner in owners {
                if let Owner::Place(place) = owner {
                    self.lose_names_of(&place, span, Some(&values));
                }
            }
        }
    }

    /// `map.values` and `map.entries` give a second owner for each value.
    pub(super) fn copy_map_values(&mut self, callee: &Callee, types: &[String], span: Span) {
        let copies = ["aic_map_values_intrinsic", "aic_map_entries_intrinsic"];
        if !copies.contains(&callee.name.as_str()) {
            return;
        }
        let args = types.first().map(|ty| type_args(&self.analysis.expand(ty)));
        let value = args.and_then(|args| args.get(1).cloned());
        if let Some(Holds::Generic(params)) = value.map(|value| self.holds(&value)) {
            self.copies_type_params(&params, span);
        }
    }

    /// The types with one owner that a value of a map in `ty` has or contains. `inside`
    /// says that `ty` itself is in such a value.
    fn collect_map_values(&self, ty: &str, inside: bool, found: &mut BTreeSet<String>) {
        let mut seen = BTreeSet::new();
        let mut open = vec![(ty.to_string(), inside)];
        while let Some((ty, inside)) = open.pop() {
            let ty = self.analysis.expand(&ty);
            if !self.holds(&ty).any() || !seen.insert((ty.clone(), inside)) {
                continue;
            }
            let args = type_args(&ty);
            let short = short_name(&ty);
            if short == "Map" {
                open.extend(args.get(1).map(|value| (value.clone(), true)));
            } else {
                let parts = self.analysis.declared_parts(short, &args);
                open.extend(parts.into_iter().chain(args).map(|part| (part, inside)));
            }
            if inside {
                found.insert(ty);
            }
        }
    }

    /// Whether a name of type `ty` can be a name for one of the `values`, or for a part of
    /// one. A name for the map around them has another type.
    pub(super) fn can_name(&self, ty: &str, values: &BTreeSet<String>) -> bool {
        let mut seen = BTreeSet::new();
        let mut open = vec![ty.to_string()];
        while let Some(ty) = open.pop() {
            let ty = self.analysis.expand(&ty);
            if !self.holds(&ty).any() || !seen.insert(ty.clone()) {
                continue;
            }
            let args = type_args(&ty);
            let short = short_name(&ty);
            if values.contains(&ty) || short == "dyn" {
                return true;
            }
            // The values of a map belong to the map, so a name for the map is none for them.
            if short != "Map" {
                open.extend(self.analysis.declared_parts(short, &args));
                open.extend(args);
            }
        }
        false
    }
}
