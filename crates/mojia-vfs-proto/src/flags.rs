//! 位标志的线格式：**一律一个整数**。
//!
//! bitflags 自带的 serde 是 `{ bits: N }` 结构体，在 CBOR 里要 3 个字节以上；
//! 而能力/属性标志在枚举里逐行走，所以这里统一成裸整数。
//!
//! 解码用 `from_bits_truncate`：**未识别的位必须丢掉，不能报错**——老客户端读到
//! 新后端的能力标志时，唯一正确的反应是"这个位我不认识，当它没有"，而不是让整个
//! 挂载挂掉（同 `docs/25` §5.3 对 `flags` 的规定）。

macro_rules! flags_serde {
    ($($t:ty => $repr:ty),* $(,)?) => {$(
        impl ::serde::Serialize for $t {
            fn serialize<S: ::serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_u64(self.bits() as u64)
            }
        }

        impl<'de> ::serde::Deserialize<'de> for $t {
            fn deserialize<D: ::serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let bits = <u64 as ::serde::Deserialize<'de>>::deserialize(d)?;
                Ok(<$t>::from_bits_truncate(bits as $repr))
            }
        }
    )*};
}

pub(crate) use flags_serde;
