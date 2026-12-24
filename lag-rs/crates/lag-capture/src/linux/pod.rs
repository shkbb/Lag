//! PipeWire's parameters ("pods"): small binary objects in which both sides of a stream name the pictures they can
//! give or take. Its C headers build them with macros, so nothing in the library does it for us.

mod t {
    pub const ID: u32 = 3;
    pub const INT: u32 = 4;
    pub const LONG: u32 = 5;
    pub const RECTANGLE: u32 = 10;
    pub const FRACTION: u32 = 11;
    pub const OBJECT: u32 = 15;
    pub const CHOICE: u32 = 19;
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Value {
    Id(u32),
    Int(i32),
    Long(i64),
    Rectangle(u32, u32),
    Fraction(u32, u32),
}
impl Value {
    fn kind(self) -> u32 {
        match self {
            Self::Id(_) => t::ID,
            Self::Int(_) => t::INT,
            Self::Long(_) => t::LONG,
            Self::Rectangle(..) => t::RECTANGLE,
            Self::Fraction(..) => t::FRACTION,
        }
    }
    fn bytes(self) -> Vec<u8> {
        let two = |a: u32, b: u32| [a.to_ne_bytes(), b.to_ne_bytes()].concat();
        match self {
            Self::Id(v) => v.to_ne_bytes().to_vec(),
            Self::Int(v) => v.to_ne_bytes().to_vec(),
            Self::Long(v) => v.to_ne_bytes().to_vec(),
            Self::Rectangle(a, b) | Self::Fraction(a, b) => two(a, b),
        }
    }
    fn read(kind: u32, body: &[u8]) -> Option<Self> {
        let word = |i: usize| Some(u32::from_ne_bytes(body.get(i..i + 4)?.try_into().ok()?));
        Some(match kind {
            t::ID => Self::Id(word(0)?),
            t::INT => Self::Int(word(0)? as i32),
            t::LONG => Self::Long(i64::from_ne_bytes(body.get(..8)?.try_into().ok()?)),
            t::RECTANGLE => Self::Rectangle(word(0)?, word(4)?),
            t::FRACTION => Self::Fraction(word(0)?, word(4)?),
            _ => return None,
        })
    }
}
/// What a property may be.
#[derive(Debug, Clone)]
pub enum Is {
    Exactly(Value),
    /// The best one first.
    OneOf(Vec<Value>),
    /// The wish, the least, the most.
    Between(Value, Value, Value),
    /// Any of these bits.
    AnyBits(i32),
}
/// The other side may not leave the property out.
pub const MANDATORY: u32 = 1 << 3;
/// The other side picks one of the choices; we take whichever it is.
pub const DONT_FIXATE: u32 = 1 << 4;

fn pad(out: &mut Vec<u8>) {
    out.resize(out.len().next_multiple_of(8), 0);
}
fn head(out: &mut Vec<u8>, size: usize, kind: u32) {
    out.extend((size as u32).to_ne_bytes());
    out.extend(kind.to_ne_bytes());
}
/// An object of `kind` answering for the parameter `id`. In a `u64` buffer, because it is read as 8-byte aligned.
pub fn object(kind: u32, id: u32, properties: &[(u32, u32, Is)]) -> Vec<u64> {
    let mut body = Vec::new();
    body.extend(kind.to_ne_bytes());
    body.extend(id.to_ne_bytes());
    for (key, flags, what) in properties {
        body.extend(key.to_ne_bytes());
        body.extend(flags.to_ne_bytes());
        let (how, values) = match what {
            Is::Exactly(v) => {
                let bytes = v.bytes();
                head(&mut body, bytes.len(), v.kind());
                body.extend(bytes);
                pad(&mut body);
                continue;
            }
            Is::Between(wish, least, most) => (1u32, vec![*wish, *least, *most]),
            // the wish stands apart from the list and is repeated in it
            Is::OneOf(list) => (3, list.first().copied().into_iter().chain(list.iter().copied()).collect()),
            Is::AnyBits(bits) => (4, vec![Value::Int(*bits)]),
        };
        let Some(first) = values.first() else { continue };
        let size = first.bytes().len();
        head(&mut body, 16 + size * values.len(), t::CHOICE);
        body.extend(how.to_ne_bytes());
        body.extend(0u32.to_ne_bytes());
        head(&mut body, size, first.kind());
        values.iter().for_each(|v| body.extend(v.bytes()));
        pad(&mut body);
    }
    let mut out = Vec::new();
    head(&mut out, body.len(), t::OBJECT);
    out.extend(body);
    pad(&mut out);
    out.as_chunks::<8>().0.iter().map(|b| u64::from_ne_bytes(*b)).collect()
}
/// The properties of an object the other side sent: key, flags, value (the first one of a choice).
pub fn properties(pod: &[u8]) -> Vec<(u32, u32, Value)> {
    fn all(pod: &[u8]) -> Option<Vec<(u32, u32, Value)>> {
        let word = |i: usize| Some(u32::from_ne_bytes(pod.get(i..i + 4)?.try_into().ok()?));
        let end = 8 + word(0)? as usize;
        if word(4)? != t::OBJECT || end > pod.len() {
            return None;
        }
        let (mut at, mut found) = (16, Vec::new());
        while at + 16 <= end {
            let (key, flags, size, kind) = (word(at)?, word(at + 4)?, word(at + 8)? as usize, word(at + 12)?);
            let body = pod.get(at + 16..(at + 16).checked_add(size)?)?;
            let value = match kind {
                t::CHOICE => word(at + 16 + 12).and_then(|kind| Value::read(kind, body.get(16..)?)),
                _ => Value::read(kind, body),
            };
            found.extend(value.map(|v| (key, flags, v)));
            at = (at + 16 + size).next_multiple_of(8);
        }
        Some(found)
    }
    all(pod).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn bytes(pod: &[u64]) -> Vec<u8> {
        pod.iter().flat_map(|w| w.to_ne_bytes()).collect()
    }
    #[test]
    fn what_is_written_is_read_back() {
        let pod = object(
            262147,
            4,
            &[
                (1, 0, Is::Exactly(Value::Id(2))),
                (131074, MANDATORY | DONT_FIXATE, Is::OneOf(vec![Value::Long(5), Value::Long(0)])),
                (131075, 0, Is::Between(Value::Rectangle(1920, 1080), Value::Rectangle(1, 1), Value::Rectangle(9, 9))),
                (131076, 0, Is::Exactly(Value::Fraction(0, 1))),
                (6, 0, Is::AnyBits(8)),
            ],
        );
        let read = properties(&bytes(&pod));
        assert_eq!(
            read,
            [
                (1, 0, Value::Id(2)),
                (131074, 24, Value::Long(5)),
                (131075, 0, Value::Rectangle(1920, 1080)),
                (131076, 0, Value::Fraction(0, 1)),
                (6, 0, Value::Int(8)),
            ]
        );
    }
    #[test]
    fn the_layout_is_pipewires() {
        // SPA_POD_Object(5, 6, SPA_POD_Prop(7, SPA_POD_CHOICE_ENUM_Int(2, 1, 2))) from spa/pod/builder.h
        let words: Vec<u32> = bytes(&object(5, 6, &[(7, 0, Is::OneOf(vec![Value::Int(1), Value::Int(2)]))]))
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| u32::from_ne_bytes(*b))
            .collect();
        assert_eq!(words, [56, 15, 5, 6, 7, 0, 28, 19, 3, 0, 4, 4, 1, 1, 2, 0]);
    }
    #[test]
    fn rubbish_is_no_format() {
        let good = bytes(&object(5, 6, &[(7, 0, Is::Exactly(Value::Int(1)))]));
        for n in 0..good.len() {
            assert!(properties(&good[..n]).is_empty());
        }
        let mut long = good.clone();
        long[24..28].copy_from_slice(&u32::MAX.to_ne_bytes()); // a property longer than the object
        assert!(properties(&long).is_empty());
    }
}
