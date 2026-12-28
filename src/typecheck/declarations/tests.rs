use super::*;

/// The old fixed point, deliberately independent of the worklist. Count the
/// last traversal for the graph as well as the sweeps over the parameters.
fn by_sweeps(declarations: &Declarations) -> InlineContents<'_> {
    let mut out = InlineContents::default();
    let mut final_pass = false;
    loop {
        let before = out.params.len();
        for (key, owner) in declarations.iter() {
            for (part, (_, ty)) in owner.parts.iter().enumerate() {
                let mut stack = vec![ty.clone()];
                let mut found = BTreeSet::new();
                while let Some(current) = stack.pop() {
                    out.visits += 1;
                    if let Some(i) = owner.generics.iter().position(|param| *param == current) {
                        found.insert(i);
                        continue;
                    }
                    let args = extract_generic_args(&current).unwrap_or_default();
                    match base_type_name(&current) {
                        TUPLE_INTERNAL_NAME | "Option" | "Result" | "Ref" | "RefMut" | "Async" => {
                            stack.extend(args);
                            continue;
                        }
                        "Fn" => continue,
                        _ => {}
                    }
                    if parse_dyn_trait_name(&current).is_some() {
                        continue;
                    }
                    if let Some(target) = resolve_declaration(&key.0, &current, declarations) {
                        if final_pass {
                            out.contained.insert((key, part, target));
                        }
                        for (index, arg) in args.into_iter().enumerate() {
                            if out.params.contains(&(target, index)) {
                                stack.push(arg);
                            }
                        }
                    }
                }
                out.params.extend(found.into_iter().map(|i| (key, i)));
            }
        }
        if final_pass {
            return out;
        }
        final_pass = before == out.params.len();
    }
}

fn declaration(params: &[&str], parts: &[&str]) -> TypeDeclaration {
    TypeDeclaration {
        generics: params.iter().map(|p| p.to_string()).collect(),
        parts: parts
            .iter()
            .enumerate()
            .map(|(i, ty)| (i.to_string(), ty.to_string()))
            .collect(),
        is_enum: false,
    }
}

fn chain(order: &[usize]) -> Declarations {
    let mut types = BTreeMap::new();
    for (i, name) in order.iter().enumerate() {
        let ty = match order.get(i + 1) {
            Some(next) => format!("S{next:04}[T]"),
            None => "T".to_string(),
        };
        types.insert(
            ("app".to_string(), format!("S{name:04}")),
            declaration(&["T"], &[&ty]),
        );
    }
    types.into()
}

#[test]
fn a_chain_visits_each_type_occurrence_once_in_any_name_order() {
    for n in [32, 64, 128, 256] {
        let forward = (0..n).collect::<Vec<_>>();
        let backward = (0..n).rev().collect::<Vec<_>>();
        let shuffled = (0..n).map(|i| (i * 73 + 17) % n).collect::<Vec<_>>();
        for (order, names) in [
            ("forward", forward),
            ("backward", backward),
            ("shuffled", shuffled),
        ] {
            let types = chain(&names);
            let old = by_sweeps(&types);
            let new = types.inline_contents();
            assert_eq!(old.params, new.params);
            assert_eq!(old.contained, new.contained);
            assert_eq!(new.visits, 2 * n - 1);
            assert_eq!(new.params.len(), n);
            assert_eq!(new.contained.len(), n - 1);
            assert!(new.deferred < n);
            println!(
                "{order} n={n} visits={} -> {} params={} deferred={}",
                old.visits,
                new.visits,
                new.params.len(),
                new.deferred
            );
        }
    }
}

#[test]
fn only_the_arguments_of_inline_parameters_propagate() {
    let mut types = BTreeMap::new();
    let mut add = |module: &str, name: &str, params: &[&str], parts: &[&str]| {
        types.insert(
            (module.to_string(), name.to_string()),
            declaration(params, parts),
        );
    };
    // The diamond reaches T through the second parameter of Branch on both sides.
    add("a", "Diamond", &["T", "U"], &["Left[T, U]", "Right[U, T]"]);
    add("a", "Left", &["A", "B"], &["Branch[B, A]"]);
    add("a", "Right", &["A", "B"], &["Branch[A, B]"]);
    add(
        "a",
        "Branch",
        &["P", "Q"],
        &["Tuple[Option[Slot[Q]], other.Box[P]]"],
    );
    add("a", "Slot", &["T"], &["T"]);
    // The name Box alone says nothing about the layout.
    add("a", "Box", &["X"], &["X"]);
    add("other", "Box", &["X"], &["Int"]);
    add("a", "Vec", &["X"], &["Int"]);
    add(
        "a",
        "Node",
        &["T"],
        &["other.Box[Node[T]]", "Vec[Node[T]]", "Fn[T]", "dyn D[T]"],
    );
    add("a", "Inline", &["T"], &["Box[Inline[T]]", "Box[T]"]);
    // With and without a starting fact, also for recursive uses in one field.
    add("a", "A", &["X", "Y"], &["B[Y, X]"]);
    add(
        "a",
        "B",
        &["X", "Y"],
        &["A[Y, X]", "Async[Result[Ref[X], RefMut[X]]]"],
    );
    add("a", "C", &["X"], &["D[X]"]);
    add("a", "D", &["X"], &["C[X]"]);
    add("a", "SelfUse", &["X", "Y"], &["Tuple[SelfUse[Y, X], Y]"]);
    add("a", "Broken", &["X"], &["Missing[X]", "Slot[Int, X]"]);
    let types: Declarations = types.into();
    let new = types.inline_contents();
    let old = by_sweeps(&types);
    assert_eq!(new.params, old.params);
    assert_eq!(new.contained, old.contained);
    let expected = [
        ("A", 1),
        ("B", 0),
        ("Box", 0),
        ("Branch", 1),
        ("Diamond", 0),
        ("Inline", 0),
        ("Left", 0),
        ("Right", 1),
        ("SelfUse", 0),
        ("SelfUse", 1),
        ("Slot", 0),
    ];
    let facts: Vec<_> = new
        .params
        .iter()
        .map(|(key, i)| (key.1.as_str(), *i))
        .collect();
    assert_eq!(facts, expected);
}
