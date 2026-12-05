//! The `GMSITE01` weights format.
//!
//! Layout: `b"GMSITE01"`, `u32 LE` format version (1), `u32 LE` JSON length, the UTF-8 JSON
//! header, zero padding to a 4-byte boundary, then every tensor as `f32 LE` in header order.
//! The header is
//! `{"model","version","encoding","arch":"mlp"|"gru","history":{"steps","stride"},"heads",
//! "dmg_scale","tensors":[{"name","shape"}]}`.

use serde::Deserialize;
use sha2::{Digest, Sha256};

pub use crate::encoding::ENCODING_VERSION;
use crate::encoding::{HISTORY_STEPS, HISTORY_STRIDE};

pub const MAGIC: &[u8; 8] = b"GMSITE01";
pub const FORMAT_VERSION: u32 = 1;
/// Largest weights file accepted, header included.
pub const MAX_BYTES: usize = 2 * 1024 * 1024;

#[derive(Deserialize)]
struct History {
    steps: u32,
    stride: u32,
}

#[derive(Deserialize)]
struct TensorHeader {
    name: String,
    shape: Vec<usize>,
}

#[derive(Deserialize)]
struct Header {
    model: String,
    version: u32,
    encoding: u32,
    arch: String,
    history: History,
    heads: Vec<String>,
    dmg_scale: f32,
    tensors: Vec<TensorHeader>,
}

#[derive(Debug, Clone)]
struct Tensor {
    name: String,
    shape: Vec<usize>,
    data: Vec<f32>,
}

/// A parsed `GMSITE01` file.
#[derive(Debug, Clone)]
pub struct Weights {
    pub model: String,
    pub version: u32,
    pub arch: String,
    pub heads: Vec<String>,
    /// First 12 hex chars of the SHA-256 of the file.
    pub id: String,
    /// Damage heads predict `damage / dmg_scale`.
    pub dmg_scale: f32,
    /// `(steps, stride)` of the history the model was trained with.
    pub history: (u32, u32),
    tensors: Vec<Tensor>,
}

impl Weights {
    pub fn from_bytes(b: &[u8]) -> Result<Weights, String> {
        if b.len() > MAX_BYTES {
            return Err(format!("weights are {} bytes, over the 2 MiB cap", b.len()));
        }
        if b.get(..8) != Some(MAGIC.as_slice()) {
            return Err("bad magic (expected GMSITE01)".into());
        }
        let u32_at = |at: usize| -> Result<u32, String> {
            let s = b.get(at..at + 4).ok_or("truncated header")?;
            Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        };
        let format = u32_at(8)?;
        if format != FORMAT_VERSION {
            return Err(format!("unsupported GMSITE01 format version {format}"));
        }
        let json_len = u32_at(12)? as usize;
        // Checked: a hostile length must not wrap on wasm32's 32-bit usize.
        let json_end = 16usize
            .checked_add(json_len)
            .ok_or("truncated header JSON")?;
        let json = b.get(16..json_end).ok_or("truncated header JSON")?;
        let h: Header = serde_json::from_slice(json).map_err(|e| format!("bad header JSON: {e}"))?;
        if h.encoding != ENCODING_VERSION {
            return Err(format!(
                "encoding version {} does not match the engine's {ENCODING_VERSION}",
                h.encoding
            ));
        }
        let history = (h.history.steps, h.history.stride);
        if history != (HISTORY_STEPS as u32, HISTORY_STRIDE as u32) {
            return Err(format!(
                "history {history:?} does not match the engine's ({HISTORY_STEPS}, {HISTORY_STRIDE})"
            ));
        }
        if h.arch != "mlp" && h.arch != "gru" {
            return Err(format!("unknown arch {:?}", h.arch));
        }
        let mut pos = json_end.next_multiple_of(4);
        let mut tensors = Vec::with_capacity(h.tensors.len());
        for t in h.tensors {
            let n = t
                .shape
                .iter()
                .try_fold(1usize, |a, &d| a.checked_mul(d))
                .and_then(|n| n.checked_mul(4).map(|nb| (n, nb)));
            let Some((n, nb)) = n else {
                return Err(format!("tensor {} is too large", t.name));
            };
            let s = pos
                .checked_add(nb)
                .and_then(|end| b.get(pos..end))
                .ok_or_else(|| format!("truncated tensor {}", t.name))?;
            let mut data = Vec::with_capacity(n);
            data.extend(s.as_chunks::<4>().0.iter().map(|&c| f32::from_le_bytes(c)));
            pos += nb;
            tensors.push(Tensor {
                name: t.name,
                shape: t.shape,
                data,
            });
        }
        if pos != b.len() {
            return Err(format!(
                "{} trailing bytes after the tensors",
                b.len().saturating_sub(pos)
            ));
        }
        Ok(Weights {
            model: h.model,
            version: h.version,
            arch: h.arch,
            heads: h.heads,
            id: hex::encode(Sha256::digest(b))[..12].to_string(),
            dmg_scale: h.dmg_scale,
            history,
            tensors,
        })
    }

    /// `(shape, data)` of the tensor `name`.
    pub fn tensor(&self, name: &str) -> Option<(&[usize], &[f32])> {
        self.tensors
            .iter()
            .find(|t| t.name == name)
            .map(|t| (t.shape.as_slice(), t.data.as_slice()))
    }

    /// Tensor names in file order.
    pub fn tensor_names(&self) -> impl Iterator<Item = &str> {
        self.tensors.iter().map(|t| t.name.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::{synthetic_weights, write_gmsite01};

    #[test]
    fn weights_roundtrip_synthetic() {
        let b = synthetic_weights("danger", "mlp", &["p"], 1);
        let w = Weights::from_bytes(&b).unwrap();
        assert_eq!(w.id.len(), 12);
        assert_eq!(w.model, "danger");
        assert_eq!(w.arch, "mlp");
        assert_eq!(w.heads, vec!["p".to_string()]);
        let (shape, data) = w.tensor("e.act").unwrap();
        assert_eq!(shape, &[1024, 16]);
        assert_eq!(data.len(), 1024 * 16);
        // Same seed, same bytes; another seed, another id.
        assert_eq!(b, synthetic_weights("danger", "mlp", &["p"], 1));
        assert_ne!(
            w.id,
            Weights::from_bytes(&synthetic_weights("danger", "mlp", &["p"], 2))
                .unwrap()
                .id
        );
    }

    #[test]
    fn gru_and_punish_synthetic_parse() {
        let w = Weights::from_bytes(&synthetic_weights("danger", "gru", &["p"], 3)).unwrap();
        assert_eq!(w.arch, "gru");
        let w = Weights::from_bytes(&synthetic_weights("punish", "mlp", &["dmg", "kill"], 3)).unwrap();
        assert_eq!(w.heads.len(), 2);
    }

    #[test]
    fn rejects_wrong_magic() {
        let mut b = synthetic_weights("danger", "mlp", &["p"], 1);
        b[0] = b'X';
        assert!(Weights::from_bytes(&b).unwrap_err().contains("magic"));
    }

    #[test]
    fn rejects_wrong_encoding_version() {
        let t = [("x".to_string(), vec![2], vec![1.0, 2.0])];
        let b = write_gmsite01("danger", 1, ENCODING_VERSION + 1, "mlp", &["p"], &t);
        assert!(Weights::from_bytes(&b).unwrap_err().contains("encoding"));
        let ok = write_gmsite01("danger", 1, ENCODING_VERSION, "mlp", &["p"], &t);
        assert!(Weights::from_bytes(&ok).is_ok());
    }

    #[test]
    fn rejects_truncated() {
        let b = synthetic_weights("danger", "mlp", &["p"], 1);
        assert!(Weights::from_bytes(&b[..b.len() - 4])
            .unwrap_err()
            .contains("truncated"));
        assert!(Weights::from_bytes(&b[..10]).is_err());
        let mut long = b.clone();
        long.extend_from_slice(&[0; 4]);
        assert!(Weights::from_bytes(&long).is_err());
    }

    #[test]
    fn rejects_other_history() {
        let b = synthetic_weights("danger", "mlp", &["p"], 1);
        assert_eq!(Weights::from_bytes(&b).unwrap().history, (7, 10));
        for (from, to) in [("\"steps\":7", "\"steps\":8"), ("\"stride\":10", "\"stride\":12")] {
            let at = b.windows(from.len()).position(|w| w == from.as_bytes()).unwrap();
            let mut c = b.clone();
            c[at..at + to.len()].copy_from_slice(to.as_bytes());
            assert!(Weights::from_bytes(&c).unwrap_err().contains("history"), "{to}");
        }
    }

    #[test]
    fn rejects_hostile_json_len() {
        let mut b = synthetic_weights("danger", "mlp", &["p"], 1);
        b[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(Weights::from_bytes(&b).unwrap_err().contains("truncated"));
    }

    #[test]
    fn rejects_over_2mib() {
        let t = [("big".to_string(), vec![600_000], vec![0.0; 600_000])];
        let b = write_gmsite01("danger", 1, ENCODING_VERSION, "mlp", &["p"], &t);
        assert!(b.len() > MAX_BYTES);
        assert!(Weights::from_bytes(&b).unwrap_err().contains("2 MiB"));
    }
}
