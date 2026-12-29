use serde::{
    Deserialize,
    de::{Deserializer, Visitor},
};

/// Paired with serde(default), only an absent field yields None. Decode explicit null as T.
pub(crate) fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

pub(crate) fn from_slice<'de, T: Deserialize<'de>>(bytes: &'de [u8]) -> serde_json::Result<T> {
    let mut deserializer = serde_json::Deserializer::from_slice(bytes);
    let value = T::deserialize(Object(&mut deserializer))?;
    deserializer.end()?;
    Ok(value)
}

/// Require a map at the current wire boundary while retaining Serde's field validation.
pub(crate) struct Object<D>(pub(crate) D);

impl<'de, D: Deserializer<'de>> Deserializer<'de> for Object<D> {
    type Error = D::Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        self.0.deserialize_map(visitor)
    }

    fn is_human_readable(&self) -> bool {
        self.0.is_human_readable()
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf option unit unit_struct newtype_struct seq tuple tuple_struct
        map struct enum identifier ignored_any
    }
}

// Generate a private remote schema so the ordinary Deserialize API cannot
// bypass the object boundary.
macro_rules! object_serde {
    (
        $remote:literal;
        #[serde($($rules:tt)*)]
        $(#[$attribute:meta])*
        $visibility:vis $kind:ident $name:ident { $($fields:tt)* }
    ) => {
        $(#[$attribute])*
        #[serde($($rules)*)]
        $visibility $kind $name { $($fields)* }

        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                #[derive(serde::Deserialize)]
                #[serde(remote = $remote, $($rules)*)]
                $kind Wire { $($fields)* }
                Wire::deserialize(crate::serde_object::Object(deserializer))
            }
        }
    };
}
pub(crate) use object_serde;
