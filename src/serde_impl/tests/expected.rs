use serde::Serialize;
use serde::de::value::Error as ValueError;
use serde::ser::Impossible;

/// Assert the scalar representation without allocating or enabling Serde's std
/// feature.
#[derive(Debug, Eq, PartialEq)]
pub(super) enum Expected<'a> {
    U32(u32),
    Str(&'a str),
}

impl serde::Serializer for Expected<'_> {
    type Ok = ();
    type Error = ValueError;
    type SerializeSeq = Impossible<(), ValueError>;
    type SerializeTuple = Impossible<(), ValueError>;
    type SerializeTupleStruct = Impossible<(), ValueError>;
    type SerializeTupleVariant = Impossible<(), ValueError>;
    type SerializeMap = Impossible<(), ValueError>;
    type SerializeStruct = Impossible<(), ValueError>;
    type SerializeStructVariant = Impossible<(), ValueError>;

    fn serialize_u32(self, v: u32) -> Result<(), ValueError> {
        assert_eq!(self, Self::U32(v));
        Ok(())
    }

    fn serialize_bool(self, _: bool) -> Result<(), ValueError> {
        Err(serde::ser::Error::custom("unsupported"))
    }
    fn serialize_i8(self, _: i8) -> Result<(), ValueError> {
        Err(serde::ser::Error::custom("unsupported"))
    }
    fn serialize_i16(self, _: i16) -> Result<(), ValueError> {
        Err(serde::ser::Error::custom("unsupported"))
    }
    fn serialize_i32(self, _: i32) -> Result<(), ValueError> {
        Err(serde::ser::Error::custom("unsupported"))
    }
    fn serialize_i64(self, _: i64) -> Result<(), ValueError> {
        Err(serde::ser::Error::custom("unsupported"))
    }
    fn serialize_u8(self, _: u8) -> Result<(), ValueError> {
        Err(serde::ser::Error::custom("unsupported"))
    }
    fn serialize_u16(self, _: u16) -> Result<(), ValueError> {
        Err(serde::ser::Error::custom("unsupported"))
    }
    fn serialize_u64(self, _: u64) -> Result<(), ValueError> {
        Err(serde::ser::Error::custom("unsupported"))
    }
    fn serialize_f32(self, _: f32) -> Result<(), ValueError> {
        Err(serde::ser::Error::custom("unsupported"))
    }
    fn serialize_f64(self, _: f64) -> Result<(), ValueError> {
        Err(serde::ser::Error::custom("unsupported"))
    }
    fn serialize_char(self, _: char) -> Result<(), ValueError> {
        Err(serde::ser::Error::custom("unsupported"))
    }
    fn serialize_str(self, v: &str) -> Result<(), ValueError> {
        assert_eq!(self, Expected::Str(v));
        Ok(())
    }
    fn serialize_bytes(self, _: &[u8]) -> Result<(), ValueError> {
        Err(serde::ser::Error::custom("unsupported"))
    }
    fn serialize_none(self) -> Result<(), ValueError> {
        Err(serde::ser::Error::custom("unsupported"))
    }
    fn serialize_some<T: ?Sized + Serialize>(self, _: &T) -> Result<(), ValueError> {
        Err(serde::ser::Error::custom("unsupported"))
    }
    fn serialize_unit(self) -> Result<(), ValueError> {
        Err(serde::ser::Error::custom("unsupported"))
    }
    fn serialize_unit_struct(self, _: &'static str) -> Result<(), ValueError> {
        Err(serde::ser::Error::custom("unsupported"))
    }
    fn serialize_unit_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
    ) -> Result<(), ValueError> {
        Err(serde::ser::Error::custom("unsupported"))
    }
    fn serialize_newtype_struct<T: ?Sized + Serialize>(
        self,
        _: &'static str,
        _: &T,
    ) -> Result<(), ValueError> {
        Err(serde::ser::Error::custom("unexpected newtype wrapper"))
    }
    fn serialize_newtype_variant<T: ?Sized + Serialize>(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: &T,
    ) -> Result<(), ValueError> {
        Err(serde::ser::Error::custom("unsupported"))
    }
    fn serialize_seq(self, _: Option<usize>) -> Result<Self::SerializeSeq, ValueError> {
        Err(serde::ser::Error::custom("unsupported"))
    }
    fn serialize_tuple(self, _: usize) -> Result<Self::SerializeTuple, ValueError> {
        Err(serde::ser::Error::custom("unsupported"))
    }
    fn serialize_tuple_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleStruct, ValueError> {
        Err(serde::ser::Error::custom("unsupported"))
    }
    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleVariant, ValueError> {
        Err(serde::ser::Error::custom("unsupported"))
    }
    fn serialize_map(self, _: Option<usize>) -> Result<Self::SerializeMap, ValueError> {
        Err(serde::ser::Error::custom("unsupported"))
    }
    fn serialize_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeStruct, ValueError> {
        Err(serde::ser::Error::custom("unsupported"))
    }
    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeStructVariant, ValueError> {
        Err(serde::ser::Error::custom("unsupported"))
    }
    #[cfg(not(feature = "alloc"))]
    fn collect_str<T: ?Sized + core::fmt::Display>(self, _: &T) -> Result<(), ValueError> {
        Err(serde::ser::Error::custom("unsupported"))
    }
}
