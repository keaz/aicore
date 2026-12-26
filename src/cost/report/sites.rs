//! The places in the functions of the source where something costs, or where a call goes
//! to another function of the source.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;

use super::names::Functions;
use crate::cost::events::{Event, Origin, Trace};
use crate::cost::llvm::Place;
use crate::cost::model::Costs;
use crate::cost::places::Places;

/// All that the code of a function does at one place.
#[derive(Debug, Clone)]
pub struct Site {
    /// `call:vec.push#1`: what is at the place, and its number among the equal ones of
    /// the function.
    pub key: String,
    pub origin: Origin,
    /// The first byte, and the one after the last. `None` for code without a place.
    pub range: Option<(usize, usize)>,
    pub costs: Costs,
    /// The functions that run here, by their names in the generated code.
    pub calls: BTreeSet<String>,
    pub in_loop: bool,
}

/// A place of a function: the first byte of what is there.
type At = (Origin, Option<usize>);

pub struct Sites<'a> {
    trace: &'a Trace,
    functions: &'a Functions,
    pub places: &'a Places,
    events: HashMap<&'a str, Vec<&'a Event>>,
    found: RefCell<HashMap<usize, Rc<BTreeMap<At, Site>>>>,
}

impl<'a> Sites<'a> {
    pub fn new(trace: &'a Trace, functions: &'a Functions, places: &'a Places) -> Self {
        let mut events: HashMap<&str, Vec<&Event>> = HashMap::new();
        for event in &trace.events {
            events.entry(&event.symbol).or_default().push(event);
        }
        Self {
            trace,
            functions,
            places,
            events,
            found: RefCell::default(),
        }
    }

    /// The sites of the function with this index, in the order of the source.
    pub fn of(&self, function: usize, types: &[String]) -> Vec<Site> {
        let code = &self.functions.all[function].code;
        let mut sites = self.merged(function, code.get(types).into_iter().flatten());
        for (at, site) in &mut sites {
            site.key.clone_from(&self.all_of(function)[at].key);
        }
        sites.into_values().collect()
    }

    /// The key of the site that an event of `code` belongs to.
    pub fn key_of(&self, code: &str, origin: Origin, place: Option<Place>) -> Option<String> {
        let function = self.functions.index_of(code)?;
        let at = self.at(function, origin, place);
        Some(self.all_of(function).get(&at)?.key.clone())
    }

    /// The sites of all instances together. So a site has the same key in each instance.
    fn all_of(&self, function: usize) -> Rc<BTreeMap<At, Site>> {
        if let Some(found) = self.found.borrow().get(&function) {
            return Rc::clone(found);
        }
        let code = self.functions.all[function].code.values().flatten();
        let mut sites = self.merged(function, code);
        let mut numbers: BTreeMap<String, usize> = BTreeMap::new();
        for site in sites.values_mut() {
            let number = numbers.entry(site.key.clone()).or_default();
            *number += 1;
            site.key = format!("{}#{number}", site.key);
        }
        let sites = Rc::new(sites);
        let mut found = self.found.borrow_mut();
        found.insert(function, Rc::clone(&sites));
        sites
    }

    fn at(&self, function: usize, origin: Origin, place: Option<Place>) -> At {
        let file = self.places.files.get(&self.functions.all[function].file);
        let (Some(file), Some(place)) = (file, place) else {
            return (origin, None);
        };
        let offset = file.lines.offset(place);
        let origin = file.origin_at(offset, origin).unwrap_or(origin);
        (origin, Some(offset))
    }

    /// The keys have no numbers yet.
    fn merged<'c>(
        &self,
        function: usize,
        code: impl Iterator<Item = &'c String>,
    ) -> BTreeMap<At, Site> {
        let mut sites: BTreeMap<At, Site> = BTreeMap::new();
        let file = self.places.files.get(&self.functions.all[function].file);
        let events = code.filter_map(|code| self.events.get(code.as_str()));
        for event in events.flatten() {
            let (origin, offset) = self.at(function, event.origin, event.place);
            let node = offset.and_then(|offset| file?.node_at(offset));
            let site = sites.entry((origin, offset)).or_insert_with(|| Site {
                key: match (origin, node) {
                    (Origin::Source, Some((_, what))) => what.to_string(),
                    _ => origin.name().to_string(),
                },
                origin,
                range: offset.map(|start| (start, node.map_or(start + 1, |(end, _)| end))),
                costs: Costs::default(),
                calls: BTreeSet::new(),
                in_loop: false,
            });
            site.costs.join(&event.costs, true);
            site.in_loop |= event.in_loop;
            site.calls.extend(event.calls.iter().cloned());
            site.calls.extend(event.by_address.iter().cloned());
            for callback in &event.callbacks {
                let part = &self.trace.by_target[&callback.target];
                site.costs.join(&part.costs, false);
                site.calls.extend(part.calls.iter().cloned());
                site.calls.extend(part.by_address.iter().cloned());
            }
        }
        sites
    }
}
