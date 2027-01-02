//! Reading a large enum that is on the wire as `{ "action": "message.send", "data": { … } }`, or as
//! `{ "t": "opened", "id": … }` with what is in it beside its name.
//!
//! What serde makes for `tag` and `content` holds the code for every kind up to four times over, for the two
//! orders and for lists, and for `tag` alone it reads everything through a buffer, which is all of that code once
//! more. Together that was a tenth of what a browser downloads. Here there is one of each: the tag comes first in
//! all we send, and anything else is turned round before it is read.
use std::{fmt, marker::PhantomData};

use ciborium::Value;
use serde::de::{DeserializeOwned, DeserializeSeed, Deserializer, EnumAccess, Error, IgnoredAny, IntoDeserializer, MapAccess, VariantAccess, Visitor, value::MapAccessDeserializer};

/// An enum with these names for its tag and its content, or only for its tag. `$read` is the same once more, for
/// reading only.
macro_rules! tagged {
    ($tag:literal $content:literal $same:literal $($case:literal)? $(#[$about:meta])* pub enum $name:ident as $read:ident { $($body:tt)* }) => {
        $(#[$about])*
        #[derive(Debug, Clone, PartialEq, Serialize)]
        #[serde(tag = $tag, content = $content $(, rename_all = $case)?)]
        pub enum $name { $($body)* }

        #[derive(Deserialize)]
        #[serde(remote = $same $(, rename_all = $case)?)]
        #[allow(dead_code, clippy::large_enum_variant)]
        enum $read { $($body)* }

        impl crate::tagged::Tagged for $name {
            const TAG: &'static str = $tag;
            const CONTENT: Option<&'static str> = Some($content);
            fn read<'de, A: serde::de::MapAccess<'de>>(kind: crate::tagged::Kind<A>) -> Result<Self, A::Error> {
                $read::deserialize(kind)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
                from.deserialize_struct($same, &[$tag, $content], crate::tagged::Reads(std::marker::PhantomData))
            }
        }
    };
    ($tag:literal beside $same:literal $(#[$about:meta])* pub enum $name:ident as $read:ident { $($body:tt)* }) => {
        $(#[$about])*
        #[derive(Debug, Clone, PartialEq, Serialize)]
        #[serde(tag = $tag, rename_all = "snake_case")]
        pub enum $name { $($body)* }

        #[derive(Deserialize)]
        #[serde(remote = $same, rename_all = "snake_case")]
        #[allow(dead_code, clippy::large_enum_variant)]
        enum $read { $($body)* }

        impl crate::tagged::Tagged for $name {
            const TAG: &'static str = $tag;
            const CONTENT: Option<&'static str> = None;
            fn read<'de, A: serde::de::MapAccess<'de>>(kind: crate::tagged::Kind<A>) -> Result<Self, A::Error> {
                $read::deserialize(kind)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
                from.deserialize_map(crate::tagged::Reads(std::marker::PhantomData))
            }
        }
    };
}

pub trait Tagged: DeserializeOwned {
    const TAG: &'static str;
    /// `None` if what is in it stands beside the tag.
    const CONTENT: Option<&'static str>;
    fn read<'de, A: MapAccess<'de>>(kind: Kind<A>) -> Result<Self, A::Error>;
}

pub struct Reads<T>(pub PhantomData<T>);

impl<'de, T: Tagged> Visitor<'de> for Reads<T> {
    type Value = T;

    fn expecting(&self, to: &mut fmt::Formatter) -> fmt::Result {
        write!(to, "a map with {}", T::TAG)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<T, A::Error> {
        let mut early = Vec::new();
        while let Some(key) = map.next_key::<String>()? {
            if key == T::TAG && early.is_empty() {
                return T::read(Kind { kind: map.next_value()?, map, content: T::CONTENT });
            }
            // What stands before the tag and isn't ours is nothing to wait for.
            if key == T::TAG || T::CONTENT.is_none_or(|content| key == content) {
                early.push((Value::from(key), map.next_value()?));
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        turned(early, T::TAG)
    }
}

/// Reads what came in another order: the same with the tag first.
fn turned<T: Tagged, E: Error>(mut early: Vec<(Value, Value)>, tag: &'static str) -> Result<T, E> {
    let at = early.iter().position(|(key, _)| key.as_text() == Some(tag)).ok_or_else(|| E::missing_field(tag))?;
    early[..=at].rotate_right(1);
    crate::decode(&crate::encode(&Value::Map(early))).map_err(E::custom)
}

/// Reads an `id` with a tagged enum beside it. What we send has the id first.
pub fn with_id<'de, D: Deserializer<'de>, T: Tagged>(from: D) -> Result<(u64, T), D::Error> {
    struct Both<T>(PhantomData<T>);
    impl<'de, T: Tagged> Visitor<'de> for Both<T> {
        type Value = (u64, T);

        fn expecting(&self, to: &mut fmt::Formatter) -> fmt::Result {
            write!(to, "a map with id and {}", T::TAG)
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(u64, T), A::Error> {
            let (mut id, mut early) = (None, Vec::new());
            while let Some(key) = map.next_key::<String>()? {
                match id {
                    _ if key == "id" => id = Some(map.next_value()?),
                    Some(id) if key == T::TAG && early.is_empty() => return Ok((id, T::read(Kind { kind: map.next_value()?, map, content: T::CONTENT })?)),
                    _ => early.push((Value::from(key), map.next_value()?)),
                }
            }
            Ok((id.ok_or_else(|| A::Error::missing_field("id"))?, turned(early, T::TAG)?))
        }
    }
    from.deserialize_map(Both(PhantomData))
}

/// Its kind, and what of the map comes after that: as serde takes an enum.
pub struct Kind<A> {
    kind: String,
    map: A,
    content: Option<&'static str>,
}

impl<'de, A: MapAccess<'de>> Deserializer<'de> for Kind<A> {
    type Error = A::Error;

    fn deserialize_enum<V: Visitor<'de>>(self, _: &'static str, _: &'static [&'static str], visitor: V) -> Result<V::Value, A::Error> {
        visitor.visit_enum(self)
    }

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, A::Error> {
        visitor.visit_enum(self)
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 u8 u16 u32 u64 f32 f64 char str string bytes byte_buf option unit unit_struct newtype_struct seq tuple
        tuple_struct map struct identifier ignored_any
    }
}

impl<'de, A: MapAccess<'de>> EnumAccess<'de> for Kind<A> {
    type Error = A::Error;
    type Variant = Rest<A>;

    fn variant_seed<S: DeserializeSeed<'de>>(self, seed: S) -> Result<(S::Value, Rest<A>), A::Error> {
        Ok((seed.deserialize(self.kind.into_deserializer())?, Rest { map: self.map, content: self.content }))
    }
}

pub struct Rest<A> {
    map: A,
    content: Option<&'static str>,
}

impl<'de, A: MapAccess<'de>> VariantAccess<'de> for Rest<A> {
    type Error = A::Error;

    fn unit_variant(mut self) -> Result<(), A::Error> {
        while self.map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
        Ok(())
    }

    fn newtype_variant_seed<S: DeserializeSeed<'de>>(mut self, seed: S) -> Result<S::Value, A::Error> {
        let Some(content) = self.content else { return seed.deserialize(MapAccessDeserializer::new(self.map)) };
        while let Some(key) = self.map.next_key::<String>()? {
            if key == content {
                let value = self.map.next_value_seed(seed)?;
                self.unit_variant()?;
                return Ok(value);
            }
            self.map.next_value::<IgnoredAny>()?;
        }
        Err(A::Error::missing_field(content))
    }

    fn tuple_variant<V: Visitor<'de>>(self, count: usize, visitor: V) -> Result<V::Value, A::Error> {
        self.newtype_variant_seed(Tuple(count, visitor))
    }

    fn struct_variant<V: Visitor<'de>>(self, fields: &'static [&'static str], visitor: V) -> Result<V::Value, A::Error> {
        if self.content.is_none() {
            return visitor.visit_map(self.map);
        }
        self.newtype_variant_seed(Fields(fields, visitor))
    }
}

struct Tuple<V>(usize, V);

impl<'de, V: Visitor<'de>> DeserializeSeed<'de> for Tuple<V> {
    type Value = V::Value;

    fn deserialize<D: Deserializer<'de>>(self, from: D) -> Result<V::Value, D::Error> {
        from.deserialize_tuple(self.0, self.1)
    }
}

struct Fields<V>(&'static [&'static str], V);

impl<'de, V: Visitor<'de>> DeserializeSeed<'de> for Fields<V> {
    type Value = V::Value;

    fn deserialize<D: Deserializer<'de>>(self, from: D) -> Result<V::Value, D::Error> {
        from.deserialize_struct("", self.0, self.1)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use ciborium::Value;

    use crate::{Action, Answer, Code, Failure, FromApp, FromServer, Id, decode, encode};

    fn map(entries: &[(&str, Value)]) -> Value {
        Value::Map(entries.iter().map(|(key, value)| ((*key).into(), value.clone())).collect())
    }

    #[test]
    fn in_any_order_and_with_more_in_it() {
        let (space, name) = (Id::new(), "Den");
        let action = Action::SpaceCreate { space, name: name.into() };
        let id = Value::serialized(&space).unwrap();
        let (kind, extra) = (Value::from("space.create"), Value::from(7));
        let straight = map(&[("space", id.clone()), ("name", name.into())]);
        let turned = map(&[("later", extra.clone()), ("name", name.into()), ("space", id)]);
        for data in [straight, turned] {
            for whole in [
                vec![("action", kind.clone()), ("data", data.clone())],
                vec![("data", data.clone()), ("action", kind.clone())],
                vec![("later", extra.clone()), ("action", kind.clone()), ("later", extra.clone()), ("data", data.clone()), ("last", extra.clone())],
                vec![("later", extra.clone()), ("data", data.clone()), ("later", extra.clone()), ("action", kind.clone()), ("last", extra.clone())],
            ] {
                assert_eq!(decode::<Action>(&encode(&map(&whole))).as_ref(), Ok(&action), "{whole:?}");
                // Two in one frame are read one after the other, and none leaves anything of itself behind.
                let two = Value::Array(vec![map(&whole), map(&whole)]);
                assert_eq!(decode::<Vec<Action>>(&encode(&two)), Ok(vec![action.clone(), action.clone()]));
                let mut frame = vec![("id", Value::from(3))];
                frame.extend(whole);
                frame.push(("t", "do".into()));
                assert_eq!(decode::<FromApp>(&encode(&map(&frame))), Ok(FromApp::Do { id: 3, action: action.clone() }));
            }
        }
    }

    #[test]
    fn what_is_missing_or_unknown_is_said() {
        let data = map(&[("space", Value::serialized(&Id::new()).unwrap())]);
        let said = |entries: &[(&str, Value)]| decode::<Action>(&encode(&map(entries))).unwrap_err();
        assert!(said(&[("data", data.clone())]).contains("action"));
        assert!(said(&[("action", "space.delete".into())]).contains("data"));
        assert!(said(&[("action", "space.create".into()), ("data", data.clone())]).contains("name"));
        assert!(said(&[("data", data.clone()), ("action", "space.fly".into())]).contains("space.fly"));
        assert!(decode::<Action>(&encode(&Value::from("space.delete"))).is_err());
    }

    /// Every order of these.
    fn orders(entries: &[(&'static str, Value)]) -> Vec<Vec<(&'static str, Value)>> {
        if entries.is_empty() {
            return vec![vec![]];
        }
        (0..entries.len()).flat_map(|first| {
            let mut rest = entries.to_vec();
            let one = rest.remove(first);
            orders(&rest).into_iter().map(move |mut order| {
                order.insert(0, one.clone());
                order
            })
        }).collect()
    }

    #[test]
    fn what_is_beside_its_kind_reads_in_any_order() {
        let (later, log) = (("later", Value::from(7)), crate::LogId::Space(Id::new()));
        let done = [("t", "done".into()), ("id", Value::from(3)), ("log", Value::serialized(&log).unwrap()), ("n", Value::from(9)), later.clone()];
        for order in orders(&done) {
            assert_eq!(decode::<FromServer>(&encode(&map(&order))), Ok(FromServer::Done { id: 3, log, n: 9 }), "{order:?}");
        }
        for order in orders(&[("t", "pong".into()), later.clone()]) {
            assert_eq!(decode::<FromServer>(&encode(&map(&order))), Ok(FromServer::Pong));
        }
        for order in orders(&[("t", "from a later server".into()), later]) {
            assert_eq!(decode::<FromServer>(&encode(&map(&order))), Ok(FromServer::Unknown));
        }
        assert!(decode::<FromServer>(&encode(&map(&[("id", Value::from(3))]))).unwrap_err().contains('t'));
        assert!(decode::<FromServer>(&encode(&map(&done[..2]))).is_err());
    }

    #[test]
    fn an_answer_reads_in_any_order() {
        let answer = Answer::Members { members: vec![], more: true, called: vec![] };
        let data = map(&[("members", Value::Array(vec![])), ("more", true.into())]);
        for order in orders(&[("t", "got".into()), ("id", Value::from(3)), ("got", "members".into()), ("data", data), ("later", Value::from(7))]) {
            assert_eq!(decode::<FromServer>(&encode(&map(&order))), Ok(FromServer::Got { id: 3, answer: answer.clone() }), "{order:?}");
        }
        let order = [("t", "got".into()), ("id", Value::from(3)), ("got", "of a later server".into()), ("data", Value::from(1))];
        assert_eq!(decode::<FromServer>(&encode(&map(&order))), Ok(FromServer::Got { id: 3, answer: Answer::Unknown }));
        assert!(decode::<FromServer>(&encode(&map(&[order[0].clone(), order[2].clone(), order[3].clone()]))).unwrap_err().contains("id"));
    }

    #[test]
    fn a_failure_keeps_all_it_says() {
        let whole = Failure { code: Code::BlockedWord, wait: Some(5), reference: Some("r".into()), word: Some("w".into()) };
        let bare = Failure { code: Code::NotFound, wait: None, reference: None, word: None };
        for failure in [whole, bare] {
            for id in [Some(3), None] {
                let frame = FromServer::Error { id, failure: failure.clone() };
                assert_eq!(decode::<FromServer>(&encode(&frame)), Ok(frame));
            }
        }
    }
}
