//! Random values of each type that `serde` can read.
//!
//! `serde` tells a [`Random`] the names of the fields and the variants while it reads, so a new
//! node, field or variant is in the values without a change here. [`Random`] makes the value in
//! Rust, and at the same time the text that `std.json` of Liyana reads as the same value.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Display, Write};

use serde::de::value::StrDeserializer;
use serde::de::{
    self, DeserializeOwned, DeserializeSeed, EnumAccess, Expected, IntoDeserializer, MapAccess,
    SeqAccess, VariantAccess, Visitor,
};
use serde::{forward_to_deserialize_any, Deserializer};

/// `std.json` reads at most 128 levels. Deeper than this, a value gets as small as it can be.
const FULL_LEVELS: usize = 60;

/// A variant without another node of its type, for each type of node that can be in itself.
const ENDS: [(&str, &str); 3] = [
    ("ExprKind", "Unit"),
    ("PatternKind", "Wildcard"),
    ("TypeKind", "Unit"),
];

/// The fields that are not in the JSON of the reference, with a value for Liyana.
const FIELDS_WITHOUT_JSON: [(&str, &str); 1] = [(
    "ImplDef",
    r#","head":{"start":0,"end":0},"has_block":false"#,
)];

#[derive(Debug)]
pub struct Problem(String);

impl Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Problem {}

impl de::Error for Problem {
    fn custom<T: Display>(text: T) -> Self {
        Self(text.to_string())
    }
}

type Done<T> = Result<T, Problem>;

pub struct Random {
    state: u64,
    /// The text for `std.json`.
    text: String,
    levels: usize,
    /// How many structs the present value can still get.
    nodes_left: usize,
    /// The field that gets a value, such as `Param.ty`.
    place: String,
    /// How often each variant of each enum was made, also when it is never.
    pub variants: BTreeMap<&'static str, BTreeMap<&'static str, usize>>,
    /// What each field had: `None` and `Some`, no elements and some, `false` and `true`.
    pub contents: BTreeMap<String, BTreeSet<&'static str>>,
}

impl Random {
    pub fn new(seed: u64) -> Self {
        Self {
            state: seed,
            text: String::new(),
            levels: 0,
            nodes_left: 0,
            place: String::new(),
            variants: BTreeMap::new(),
            contents: BTreeMap::new(),
        }
    }

    /// A value, and its text for `std.json`.
    pub fn value<T: DeserializeOwned>(&mut self) -> (T, String) {
        self.text.clear();
        self.nodes_left = 20 + self.below(200);
        let value = T::deserialize(&mut *self).expect("a random value");
        (value, std::mem::take(&mut self.text))
    }

    fn next(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mixed = (self.state ^ (self.state >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        mixed ^ (mixed >> 31)
    }

    fn below(&mut self, limit: usize) -> usize {
        (self.next() % limit as u64) as usize
    }

    fn is_small(&self) -> bool {
        self.levels > FULL_LEVELS || self.nodes_left == 0
    }

    fn add(&mut self, text: impl Display) {
        write!(self.text, "{text}").expect("write to a text");
    }

    fn open(&mut self, text: &str) {
        self.levels += 1;
        self.text.push_str(text);
    }

    fn close(&mut self, text: &str) {
        self.levels -= 1;
        self.text.push_str(text);
    }

    fn note(&mut self, content: &'static str) {
        let contents = self.contents.entry(self.place.clone()).or_default();
        contents.insert(content);
    }

    /// Small numbers, and the largest ones with so many bits.
    fn unsigned(&mut self, bits: u32) -> u64 {
        let most = u64::MAX >> (64 - bits);
        match self.below(8) {
            0 => most,
            1 => self.next() & most,
            small => small as u64 - 2,
        }
    }

    fn magnitude(&mut self) -> u128 {
        let limits = [1 << 63, 1 << 64, u128::MAX];
        match self.below(4) {
            0 => limits[self.below(3)] - self.below(3) as u128,
            1 => u128::from(self.next()) << self.below(65),
            _ => u128::from(self.unsigned(64)),
        }
    }

    /// The least frequent variant, so each one gets its turn.
    fn variant(&mut self, name: &'static str, variants: &'static [&'static str]) -> &'static str {
        let end = ENDS.iter().find(|(node, _)| *node == name);
        let chosen = match end {
            Some((_, end)) if self.is_small() => variants
                .iter()
                .find(|variant| *variant == end)
                .expect("a variant without parts"),
            _ => {
                let first = self.below(variants.len());
                let counts = self.variants.entry(name).or_default();
                for variant in variants {
                    counts.entry(variant).or_default();
                }
                let turned = variants.iter().cycle().skip(first).take(variants.len());
                turned
                    .min_by_key(|variant| counts[**variant])
                    .expect("an enum without variants")
            }
        };
        let counts = self.variants.entry(name).or_default();
        *counts.entry(chosen).or_default() += 1;
        chosen
    }
}

impl<'de> Deserializer<'de> for &mut Random {
    type Error = Problem;

    /// Only the two forms of a number with 128 bits do not say what they read.
    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Done<V::Value> {
        let magnitude = self.magnitude();
        match (&visitor as &dyn Expected).to_string().as_str() {
            "a non-negative integer or a decimal integer string" => {
                self.add(magnitude);
                visitor.visit_u128(magnitude)
            }
            "an integer or a decimal integer string" => {
                let is_negative = magnitude != 0 && self.below(2) == 0;
                let sign = if is_negative { "-" } else { "" };
                self.add(format_args!(
                    r#"{{"negative":{is_negative},"magnitude":{magnitude}}}"#
                ));
                visitor.visit_str(&format!("{sign}{magnitude}"))
            }
            other => panic!("no random value for {other}"),
        }
    }

    fn deserialize_bool<V: Visitor<'de>>(self, visitor: V) -> Done<V::Value> {
        let value = self.below(2) == 0;
        self.note(if value { "true" } else { "false" });
        self.add(value);
        visitor.visit_bool(value)
    }

    fn deserialize_i64<V: Visitor<'de>>(self, visitor: V) -> Done<V::Value> {
        let value = self.unsigned(64) as i64;
        self.add(value);
        visitor.visit_i64(value)
    }

    fn deserialize_u32<V: Visitor<'de>>(self, visitor: V) -> Done<V::Value> {
        let value = self.unsigned(32);
        self.add(value);
        visitor.visit_u64(value)
    }

    /// An `Int` of Liyana has 63 bits for it.
    fn deserialize_u64<V: Visitor<'de>>(self, visitor: V) -> Done<V::Value> {
        let value = self.unsigned(63);
        self.add(value);
        visitor.visit_u64(value)
    }

    fn deserialize_f64<V: Visitor<'de>>(self, visitor: V) -> Done<V::Value> {
        let values = [0.0, -0.0, 1.0, 0.1, 1e21, 1.5e-7, f64::MAX, 5e-324];
        let any = f64::from_bits(self.next());
        let value = match self.below(16) {
            at if at < values.len() => values[at],
            _ if any.is_finite() => any,
            _ => 2.5,
        };
        self.add(format_args!("{value:e}"));
        visitor.visit_f64(value)
    }

    /// Its text is the number of the character.
    fn deserialize_char<V: Visitor<'de>>(self, visitor: V) -> Done<V::Value> {
        let values = [
            'a', '"', '\\', '\0', '\n', '\u{1f}', '\u{7f}', 'é', '漢', '😀', '{',
        ];
        let value = values[self.below(values.len())];
        self.add(value as u32);
        visitor.visit_char(value)
    }

    fn deserialize_string<V: Visitor<'de>>(self, visitor: V) -> Done<V::Value> {
        let parts = ["a", "Int", " ", "\"", "\\", "\n", "\u{1}", "é", "😀", "{x}"];
        let length = self.below(4);
        let value: String = (0..length)
            .map(|_| parts[self.below(parts.len())])
            .collect();
        self.add(serde_json::to_string(&value).expect("JSON"));
        visitor.visit_string(value)
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Done<V::Value> {
        if self.is_small() || self.below(2) == 0 {
            self.note("None");
            self.add(r#"{"tag":"None","value":null}"#);
            return visitor.visit_none();
        }
        self.note("Some");
        self.open(r#"{"tag":"Some","value":"#);
        let value = visitor.visit_some(&mut *self)?;
        self.close("}");
        Ok(value)
    }

    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Done<V::Value> {
        let length = if self.is_small() { 0 } else { self.below(4) };
        self.note(if length == 0 { "empty" } else { "full" });
        self.open("[");
        let place = self.place.clone();
        let value = visitor.visit_seq(Parts::new(self, length, None))?;
        self.place = place;
        self.close("]");
        Ok(value)
    }

    fn deserialize_tuple<V: Visitor<'de>>(self, length: usize, visitor: V) -> Done<V::Value> {
        self.open("{");
        let place = self.place.clone();
        let value = visitor.visit_seq(Parts::new(self, length, Some(&place)))?;
        self.place = place;
        self.close("}");
        Ok(value)
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Done<V::Value> {
        self.nodes_left = self.nodes_left.saturating_sub(1);
        self.open("{");
        let value = visitor.visit_map(Fields::new(self, name, fields))?;
        if let Some((_, text)) = FIELDS_WITHOUT_JSON.iter().find(|(node, _)| *node == name) {
            self.add(text);
        }
        self.close("}");
        Ok(value)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Done<V::Value> {
        let variant = self.variant(name, variants);
        self.open("{");
        self.add(format_args!(r#""tag":"{variant}","value":"#));
        let place = std::mem::replace(&mut self.place, format!("{name}::{variant}"));
        let value = visitor.visit_enum(Chosen {
            random: &mut *self,
            variant,
        })?;
        self.place = place;
        self.close("}");
        Ok(value)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        visitor: V,
    ) -> Done<V::Value> {
        visitor.visit_newtype_struct(self)
    }

    // A form that no node has. `deserialize_any` refuses it.
    forward_to_deserialize_any! {
        i8 i16 i32 i128 u8 u16 u128 f32 str bytes byte_buf unit unit_struct tuple_struct map
        identifier ignored_any
    }
}

/// The elements of a list, or the parts of a tuple.
struct Parts<'a> {
    random: &'a mut Random,
    length: usize,
    at: usize,
    /// A tuple has a name for each part, and a place of its own for it.
    tuple: Option<String>,
}

impl<'a> Parts<'a> {
    fn new(random: &'a mut Random, length: usize, tuple: Option<&str>) -> Self {
        Self {
            random,
            length,
            at: 0,
            tuple: tuple.map(str::to_string),
        }
    }
}

impl<'de> SeqAccess<'de> for Parts<'_> {
    type Error = Problem;

    fn next_element_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Done<Option<T::Value>> {
        if self.at == self.length {
            return Ok(None);
        }
        if self.at > 0 {
            self.random.add(",");
        }
        match &self.tuple {
            Some(place) => {
                self.random.place = format!("{place}.{}", self.at);
                self.random.add(format_args!(r#""{}":"#, self.at));
            }
            None if self.at == 0 => self.random.place.push_str("[]"),
            None => {}
        }
        self.at += 1;
        seed.deserialize(&mut *self.random).map(Some)
    }
}

struct Fields<'a> {
    random: &'a mut Random,
    name: String,
    place: String,
    fields: &'static [&'static str],
    at: usize,
}

impl<'a> Fields<'a> {
    fn new(random: &'a mut Random, name: &str, fields: &'static [&'static str]) -> Self {
        let place = random.place.clone();
        Self {
            random,
            name: name.to_string(),
            place,
            fields,
            at: 0,
        }
    }
}

impl<'de> MapAccess<'de> for Fields<'_> {
    type Error = Problem;

    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Done<Option<K::Value>> {
        let Some(field) = self.fields.get(self.at) else {
            self.random.place.clone_from(&self.place);
            return Ok(None);
        };
        let comma = if self.at > 0 { "," } else { "" };
        self.random.add(format_args!(r#"{comma}"{field}":"#));
        self.random.place = format!("{}.{field}", self.name);
        self.at += 1;
        let key: StrDeserializer<'_, Problem> = (*field).into_deserializer();
        seed.deserialize(key).map(Some)
    }

    fn next_value_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Done<T::Value> {
        seed.deserialize(&mut *self.random)
    }
}

struct Chosen<'a> {
    random: &'a mut Random,
    variant: &'static str,
}

impl<'a, 'de> EnumAccess<'de> for Chosen<'a> {
    type Error = Problem;
    type Variant = &'a mut Random;

    fn variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Done<(T::Value, Self::Variant)> {
        let name: StrDeserializer<'_, Problem> = self.variant.into_deserializer();
        Ok((seed.deserialize(name)?, self.random))
    }
}

impl<'de> VariantAccess<'de> for &mut Random {
    type Error = Problem;

    fn unit_variant(self) -> Done<()> {
        self.add("null");
        Ok(())
    }

    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Done<T::Value> {
        seed.deserialize(self)
    }

    fn tuple_variant<V: Visitor<'de>>(self, length: usize, visitor: V) -> Done<V::Value> {
        self.deserialize_tuple(length, visitor)
    }

    fn struct_variant<V: Visitor<'de>>(
        self,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Done<V::Value> {
        self.open("{");
        let name = self.place.clone();
        let value = visitor.visit_map(Fields::new(self, &name, fields))?;
        self.close("}");
        Ok(value)
    }
}
