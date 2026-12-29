//! JMap tables (`.bcsv`): the game's spreadsheets, such as which music each galaxy plays.
//!
//! A table is a header, a list of columns (each named only by a hash of its name, with an
//! offset, a mask and a type), fixed-size rows, and a pool of strings after the rows.

use super::be;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Int(i64),
    Float(f32),
    Text(String),
}

#[derive(Clone, Debug)]
struct Column {
    hash: u32,
    mask: u32,
    offset: usize,
    shift: u8,
    kind: u8,
}

#[derive(Clone, Debug)]
pub struct Table {
    columns: Vec<Column>,
    rows: Vec<Vec<Value>>,
    /// Each text cell's bytes as stored (Shift-JIS for the Japanese names), by row and column.
    raw_text: Vec<Vec<Option<Vec<u8>>>>,
}

/// The bytes of a string up to its terminator or `max`.
fn raw_cstr(d: &[u8], o: usize, max: usize) -> Option<Vec<u8>> {
    let tail = d.get(o..)?;
    let tail = &tail[..tail.len().min(max)];
    Some(tail[..tail.iter().position(|b| *b == 0).unwrap_or(tail.len())].to_vec())
}

/// The hash the game stores in place of a column's name.
pub fn name_hash(name: &str) -> u32 {
    name.bytes().fold(0u32, |h, b| {
        h.wrapping_mul(31).wrapping_add(b as i8 as i32 as u32)
    })
}

const MAX_ROWS: usize = 100_000;
const MAX_COLUMNS: usize = 512;

impl Table {
    pub fn decode(d: &[u8]) -> Option<Table> {
        let row_count = be::u32(d, 0)? as usize;
        let column_count = be::u32(d, 4)? as usize;
        let data_offset = be::u32(d, 8)? as usize;
        let row_size = be::u32(d, 12)? as usize;
        if row_count > MAX_ROWS || column_count > MAX_COLUMNS {
            return None;
        }
        let mut columns = Vec::with_capacity(column_count);
        for i in 0..column_count {
            let o = 16 + i * 12;
            columns.push(Column {
                hash: be::u32(d, o)?,
                mask: be::u32(d, o + 4)?,
                offset: be::u16(d, o + 8)? as usize,
                shift: be::u8(d, o + 10)?,
                kind: be::u8(d, o + 11)?,
            });
        }
        let strings = data_offset.checked_add(row_count.checked_mul(row_size)?)?;
        let mut rows = Vec::with_capacity(row_count);
        let mut raw_text = Vec::with_capacity(row_count);
        for r in 0..row_count {
            let base = data_offset + r * row_size;
            let mut row = Vec::with_capacity(columns.len());
            let mut raw = Vec::with_capacity(columns.len());
            for c in &columns {
                let at = base + c.offset;
                let masked = |v: u32| ((v & c.mask) >> c.shift.min(31)) as i64;
                let value = match c.kind {
                    0 | 3 => Value::Int(masked(be::u32(d, at)?) as i32 as i64),
                    2 => Value::Float(be::f32(d, at)?),
                    4 => Value::Int(masked(be::u16(d, at)? as u32)),
                    5 => Value::Int(masked(be::u8(d, at)? as u32)),
                    1 => Value::Text(be::cstr(d, at, 32)?),
                    6 => {
                        let o = strings.checked_add(be::u32(d, at)? as usize)?;
                        Value::Text(be::cstr(d, o, 256)?)
                    }
                    _ => return None,
                };
                raw.push(match c.kind {
                    1 => raw_cstr(d, at, 32),
                    6 => raw_cstr(d, strings.checked_add(be::u32(d, at)? as usize)?, 256),
                    _ => None,
                });
                row.push(value);
            }
            rows.push(row);
            raw_text.push(raw);
        }
        Some(Table { columns, rows, raw_text })
    }

    /// A text cell's bytes as the file has them: the way to compare Japanese names, which
    /// [`Table::text`] can only give with their non-ASCII letters replaced.
    pub fn text_bytes(&self, row: usize, name: &str) -> Option<&[u8]> {
        let hash = name_hash(name);
        let column = self.columns.iter().position(|c| c.hash == hash)?;
        self.raw_text.get(row)?.get(column)?.as_deref()
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn has_column(&self, name: &str) -> bool {
        let hash = name_hash(name);
        self.columns.iter().any(|c| c.hash == hash)
    }

    pub fn value(&self, row: usize, name: &str) -> Option<&Value> {
        let hash = name_hash(name);
        let column = self.columns.iter().position(|c| c.hash == hash)?;
        self.rows.get(row)?.get(column)
    }

    pub fn text(&self, row: usize, name: &str) -> Option<&str> {
        match self.value(row, name)? {
            Value::Text(s) => Some(s),
            _ => None,
        }
    }

    pub fn int(&self, row: usize, name: &str) -> Option<i64> {
        match self.value(row, name)? {
            Value::Int(v) => Some(*v),
            _ => None,
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
pub mod tests {
    use super::*;

    /// Builds a table whose columns are all either text (pooled strings) or 32-bit numbers.
    pub fn build(columns: &[&str], rows: &[Vec<Value>]) -> Vec<u8> {
        let row_size = columns.len() * 4;
        let data_offset = 16 + columns.len() * 12;
        let mut out = Vec::new();
        out.extend_from_slice(&(rows.len() as u32).to_be_bytes());
        out.extend_from_slice(&(columns.len() as u32).to_be_bytes());
        out.extend_from_slice(&(data_offset as u32).to_be_bytes());
        out.extend_from_slice(&(row_size as u32).to_be_bytes());
        let kinds: Vec<u8> = (0..columns.len())
            .map(|c| match rows.first().map(|r| &r[c]) {
                Some(Value::Text(_)) => 6,
                Some(Value::Float(_)) => 2,
                _ => 0,
            })
            .collect();
        for (i, name) in columns.iter().enumerate() {
            out.extend_from_slice(&name_hash(name).to_be_bytes());
            out.extend_from_slice(&u32::MAX.to_be_bytes());
            out.extend_from_slice(&((i * 4) as u16).to_be_bytes());
            out.push(0);
            out.push(kinds[i]);
        }
        let mut pool: Vec<u8> = Vec::new();
        for row in rows {
            for value in row {
                let word = match value {
                    Value::Int(v) => *v as u32,
                    Value::Float(f) => f.to_bits(),
                    Value::Text(s) => {
                        let at = pool.len() as u32;
                        pool.extend_from_slice(s.as_bytes());
                        pool.push(0);
                        at
                    }
                };
                out.extend_from_slice(&word.to_be_bytes());
            }
        }
        out.extend_from_slice(&pool);
        out
    }

    #[test]
    fn hashes_match_the_game() {
        // Column names seen in the game's own tables.
        assert_eq!(name_hash("StageName"), 0xE4EC_2289);
        assert_eq!(name_hash(""), 0);
        assert_eq!(name_hash("a"), 97);
        assert_eq!(name_hash("ab"), 97 * 31 + 98);
    }

    #[test]
    fn rows_read_back() {
        let bytes = build(
            &["StageName", "ScenarioNo", "BgmIdName"],
            &[
                vec![
                    Value::Text("MokumokuValleyGalaxy".into()),
                    Value::Int(0),
                    Value::Text("MBGM_SMG2_GALAXY_07".into()),
                ],
                vec![
                    Value::Text("WorldMap02Galaxy".into()),
                    Value::Int(-1),
                    Value::Text("".into()),
                ],
            ],
        );
        let table = Table::decode(&bytes).unwrap();
        assert_eq!(table.len(), 2);
        assert!(table.has_column("BgmIdName"));
        assert!(!table.has_column("Nope"));
        assert_eq!(table.text(0, "StageName"), Some("MokumokuValleyGalaxy"));
        assert_eq!(table.text(0, "BgmIdName"), Some("MBGM_SMG2_GALAXY_07"));
        assert_eq!(table.int(1, "ScenarioNo"), Some(-1));
        assert_eq!(table.text(1, "BgmIdName"), Some(""));
        assert_eq!(table.text(2, "StageName"), None);
        assert_eq!(table.int(0, "StageName"), None);
    }

    #[test]
    fn damaged_tables_are_refused() {
        let bytes = build(&["A"], &[vec![Value::Text("x".into())]]);
        assert!(Table::decode(&bytes[..20]).is_none());
        assert!(Table::decode(&[0xFF; 16]).is_none());
    }
}
