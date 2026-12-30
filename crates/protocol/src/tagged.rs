//! Reading a large enum that is on the wire as `{ "action": "message.send", "data": { … } }`.
//!
//! What serde makes for `tag` and `content` holds the code for every kind up to four times over, for the two
//! orders and for lists. For `Action` that was a tenth of what a browser downloads. Here there is one of each: the
//! tag comes first in all we send, and anything else is turned round before it is read.
use ciborium::Value;
use serde::de::{DeserializeSeed, Deserializer, EnumAccess, Error, IgnoredAny, IntoDeserializer, MapAccess, VariantAccess, Visitor};

/// An enum with these names for its tag and its content. `$read` is the same once more, for reading only.
macro_rules! tagged {
    ($tag:literal $content:literal $same:literal $(#[$about:meta])* pub enum $name:ident as $read:ident { $($body:tt)* }) => {
        $(#[$about])*
        #[derive(Debug, Clone, PartialEq, Serialize)]
        #[serde(tag = $tag, content = $content)]
        pub enum $name { $($body)* }

        #[derive(Deserialize)]
        #[serde(remote = $same)]
        #[allow(dead_code)]
        enum $read { $($body)* }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
                struct Reads;
                impl<'de> serde::de::Visitor<'de> for Reads {
                    type Value = $name;
                    fn expecting(&self, to: &mut std::fmt::Formatter) -> std::fmt::Result {
                        write!(to, "{} and {}", $tag, $content)
                    }
                    fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> Result<$name, A::Error> {
                        match crate::tagged::start(map, [$tag, $content])? {
                            crate::tagged::Start::Straight(kind) => $read::deserialize(kind),
                            crate::tagged::Start::Turned(bytes) => crate::decode(&bytes).map_err(serde::de::Error::custom),
                        }
                    }
                }
                from.deserialize_struct($same, &[$tag, $content], Reads)
            }
        }
    };
}

type Names = [&'static str; 2];

pub enum Start<A> {
    /// The tag came first, so the rest is read as it comes.
    Straight(Kind<A>),
    /// The content did: this is the same with the tag first.
    Turned(Vec<u8>),
}

pub fn start<'de, A: MapAccess<'de>>(mut map: A, names: Names) -> Result<Start<A>, A::Error> {
    let [tag, content] = names;
    let mut early: Option<Value> = None;
    while let Some(key) = map.next_key::<String>()? {
        if key == content && early.is_none() {
            early = Some(map.next_value()?);
        } else if key != tag {
            map.next_value::<IgnoredAny>()?;
        } else if let Some(early) = early {
            let kind: String = map.next_value()?;
            while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
            return Ok(Start::Turned(crate::encode(&Value::Map(vec![(tag.into(), kind.into()), (content.into(), early)]))));
        } else {
            return Ok(Start::Straight(Kind { kind: map.next_value()?, map, content }));
        }
    }
    Err(A::Error::missing_field(tag))
}

/// Its kind, and what of the map comes after that: as serde takes an enum.
pub struct Kind<A> {
    kind: String,
    map: A,
    content: &'static str,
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
    content: &'static str,
}

impl<'de, A: MapAccess<'de>> VariantAccess<'de> for Rest<A> {
    type Error = A::Error;

    fn unit_variant(mut self) -> Result<(), A::Error> {
        while self.map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
        Ok(())
    }

    fn newtype_variant_seed<S: DeserializeSeed<'de>>(mut self, seed: S) -> Result<S::Value, A::Error> {
        while let Some(key) = self.map.next_key::<String>()? {
            if key == self.content {
                let value = self.map.next_value_seed(seed)?;
                self.unit_variant()?;
                return Ok(value);
            }
            self.map.next_value::<IgnoredAny>()?;
        }
        Err(A::Error::missing_field(self.content))
    }

    fn tuple_variant<V: Visitor<'de>>(self, count: usize, visitor: V) -> Result<V::Value, A::Error> {
        self.newtype_variant_seed(Tuple(count, visitor))
    }

    fn struct_variant<V: Visitor<'de>>(self, fields: &'static [&'static str], visitor: V) -> Result<V::Value, A::Error> {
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

    use crate::{Action, FromApp, Id, decode, encode};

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
}
