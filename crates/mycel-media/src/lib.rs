//! Media blobs (DESIGN.md §8): chunked file encryption and photo preparation.

use anyhow::{Result, anyhow};
use chacha20poly1305::aead::stream::{DecryptorBE32, EncryptorBE32};
use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{ChaCha20Poly1305, KeyInit, XChaCha20Poly1305};
use image::{DynamicImage, ImageDecoder, ImageReader, imageops::FilterType};
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::Path;

/// Plaintext chunk size (§8.1); each ciphertext chunk is 16 bytes longer (Poly1305 tag).
pub const CHUNK: usize = 256 << 10;
// A fresh key per file, so a fixed nonce prefix is safe; the STREAM counter and last-chunk flag stop reordering and truncation.
const NONCE: [u8; 19] = [0; 19];

fn read_chunk(r: &mut impl Read, n: usize) -> Result<Vec<u8>> {
    let mut v = Vec::with_capacity(n);
    r.by_ref().take(n as u64).read_to_end(&mut v)?;
    Ok(v)
}

/// Encrypts `src` into `dst` with a new random key (XChaCha20-Poly1305 STREAM, 256 KiB chunks).
pub fn encrypt(src: &Path, dst: &Path) -> Result<[u8; 32]> {
    let mut key = [0u8; 32];
    getrandom::fill(&mut key).map_err(|e| anyhow!("rng: {e}"))?;
    encrypt_with(src, dst, &key)?;
    Ok(key)
}

/// [`encrypt`] with a given key: the same file and key give the same ciphertext (blob hash).
pub fn encrypt_with(src: &Path, dst: &Path, key: &[u8; 32]) -> Result<()> {
    let mut enc = EncryptorBE32::from_aead(XChaCha20Poly1305::new(key.into()), &NONCE.into());
    let mut r = BufReader::new(File::open(src)?);
    let mut w = BufWriter::new(File::create(dst)?);
    let mut cur = read_chunk(&mut r, CHUNK)?;
    loop {
        let next = read_chunk(&mut r, CHUNK)?;
        if next.is_empty() {
            let ct = enc
                .encrypt_last(cur.as_slice())
                .map_err(|_| anyhow!("encrypt"))?;
            w.write_all(&ct)?;
            break;
        }
        w.write_all(
            &enc.encrypt_next(cur.as_slice())
                .map_err(|_| anyhow!("encrypt"))?,
        )?;
        cur = next;
    }
    w.flush()?;
    Ok(())
}

/// Decrypts a blob made by [`encrypt`]; fails on any tampered, reordered or missing chunk.
pub fn decrypt(src: &Path, dst: &Path, key: &[u8; 32]) -> Result<()> {
    let mut dec = DecryptorBE32::from_aead(XChaCha20Poly1305::new(key.into()), &NONCE.into());
    let mut r = BufReader::new(File::open(src)?);
    let mut w = BufWriter::new(File::create(dst)?);
    let n = CHUNK + 16;
    let mut cur = read_chunk(&mut r, n)?;
    loop {
        let next = read_chunk(&mut r, n)?;
        let bad = |_| anyhow!("blob does not decrypt");
        if next.is_empty() {
            w.write_all(&dec.decrypt_last(cur.as_slice()).map_err(bad)?)?;
            break;
        }
        w.write_all(&dec.decrypt_next(cur.as_slice()).map_err(bad)?)?;
        cur = next;
    }
    w.flush()?;
    Ok(())
}

/// A photo re-encoded as lossy WebP for sending: no EXIF (re-encoding drops it), upright, at most 2048 px.
pub struct Photo {
    pub webp: Vec<u8>,
    pub dims: (u32, u32),
    pub blurhash: String,
}

pub fn photo(src: &Path) -> Result<Photo> {
    let mut dec = ImageReader::open(src)?
        .with_guessed_format()?
        .into_decoder()?;
    let orientation = dec.orientation()?;
    let mut img = DynamicImage::from_decoder(dec)?;
    img.apply_orientation(orientation);
    if img.width().max(img.height()) > 2048 {
        img = img.resize(2048, 2048, FilterType::Lanczos3);
    }
    // Lossy WebP q80 (libwebp): ~25-30% smaller than JPEG q82 at similar quality.
    let rgba = img.to_rgba8();
    let webp = webp::Encoder::from_rgba(rgba.as_raw(), rgba.width(), rgba.height())
        .encode(80.0)
        .to_vec();
    let blurhash = blurhash_of(&img)?;
    Ok(Photo {
        webp,
        dims: (img.width(), img.height()),
        blurhash,
    })
}

/// GIF or animated WebP: sent as it is, since re-encoding keeps only the first frame.
pub fn animated(head: &[u8]) -> bool {
    head.starts_with(b"GIF8")
        || (head.len() > 20
            && &head[..4] == b"RIFF"
            && &head[12..16] == b"VP8X"
            && head[20] & 2 != 0)
}

/// Size and blurhash of a picture sent as it is (an animation's first frame).
pub fn still(src: &Path) -> Result<((u32, u32), String)> {
    let img = ImageReader::open(src)?.with_guessed_format()?.decode()?;
    Ok(((img.width(), img.height()), blurhash_of(&img)?))
}

/// A still sticker of one's own: at most 512 px, WebP that keeps transparency.
pub fn sticker(src: &Path) -> Result<Vec<u8>> {
    let img = ImageReader::open(src)?.with_guessed_format()?.decode()?;
    let img = if img.width().max(img.height()) > 512 {
        img.resize(512, 512, FilterType::Lanczos3)
    } else {
        img
    };
    let rgba = img.to_rgba8();
    Ok(
        webp::Encoder::from_rgba(rgba.as_raw(), rgba.width(), rgba.height())
            .encode(90.0)
            .to_vec(),
    )
}

/// A 128 px WebP thumbnail of any picture (a link preview's image).
pub fn thumb(bytes: &[u8]) -> Result<Vec<u8>> {
    let img = image::load_from_memory(bytes)?
        .thumbnail(128, 128)
        .to_rgba8();
    Ok(
        webp::Encoder::from_rgba(img.as_raw(), img.width(), img.height())
            .encode(60.0)
            .to_vec(),
    )
}

fn blurhash_of(img: &DynamicImage) -> Result<String> {
    let small = img.thumbnail(32, 32).to_rgba8();
    blurhash::encode(4, 3, small.width(), small.height(), small.as_raw())
        .map_err(|e| anyhow!("blurhash: {e:?}"))
}

/// Blurhash of an image file (a video's poster frame).
pub fn blurhash_file(src: &Path) -> Result<String> {
    blurhash_of(&ImageReader::open(src)?.with_guessed_format()?.decode()?)
}

/// Call frame (§9): `kind`, big-endian `seq`, then ChaCha20-Poly1305 of `data` with the header as AAD.
/// `key` is per sender and call, so `seq` (never repeated by that sender) is a safe nonce.
pub fn seal_frame(key: &[u8; 32], kind: u8, seq: u64, data: &[u8]) -> Vec<u8> {
    let mut pkt = vec![kind];
    pkt.extend_from_slice(&seq.to_be_bytes());
    let ct = ChaCha20Poly1305::new(key.into())
        .encrypt(
            &nonce(seq).into(),
            Payload {
                msg: data,
                aad: &pkt,
            },
        )
        .expect("chacha encrypt");
    pkt.extend_from_slice(&ct);
    pkt
}

/// Opens a `seal_frame` packet: (kind, seq, data).
pub fn open_frame(key: &[u8; 32], pkt: &[u8]) -> Result<(u8, u64, Vec<u8>)> {
    anyhow::ensure!(pkt.len() >= 9 + 16, "short frame");
    let (hdr, ct) = pkt.split_at(9);
    let seq = u64::from_be_bytes(hdr[1..].try_into()?);
    let data = ChaCha20Poly1305::new(key.into())
        .decrypt(&nonce(seq).into(), Payload { msg: ct, aad: hdr })
        .map_err(|_| anyhow!("bad frame key or tampered"))?;
    Ok((hdr[0], seq, data))
}

fn nonce(seq: u64) -> [u8; 12] {
    let mut n = [0u8; 12];
    n[4..].copy_from_slice(&seq.to_be_bytes());
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_tamper() {
        let d = tempfile::tempdir().unwrap();
        let p = |n: &str| d.path().join(n);
        for len in [0, 10, CHUNK, 2 * CHUNK + 7] {
            let data: Vec<u8> = (0..len).map(|i| (i * 7) as u8).collect();
            std::fs::write(p("a"), &data).unwrap();
            let key = encrypt(&p("a"), &p("b")).unwrap();
            let ct = std::fs::read(p("b")).unwrap();
            assert_eq!(ct.len(), len + 16 * len.div_ceil(CHUNK).max(1));
            decrypt(&p("b"), &p("c"), &key).unwrap();
            assert_eq!(std::fs::read(p("c")).unwrap(), data);
            encrypt_with(&p("c"), &p("d"), &key).unwrap();
            assert_eq!(std::fs::read(p("d")).unwrap(), ct);
            if len > CHUNK {
                // Truncated to whole chunks: the last-chunk flag catches it.
                std::fs::write(p("t"), &ct[..CHUNK + 16]).unwrap();
                assert!(decrypt(&p("t"), &p("c"), &key).is_err());
            }
        }
    }

    #[test]
    fn frame_keys() {
        let (k, other) = ([1; 32], [2; 32]);
        let pkt = seal_frame(&k, 1, 42, b"opus");
        assert_eq!(open_frame(&k, &pkt).unwrap(), (1, 42, b"opus".to_vec()));
        assert!(open_frame(&other, &pkt).is_err());
        let mut bad = pkt.clone();
        bad[8] ^= 1; // seq is authenticated
        assert!(open_frame(&k, &bad).is_err());
    }

    #[test]
    fn photo_strips_and_shrinks() {
        let d = tempfile::tempdir().unwrap();
        let src = d.path().join("x.png");
        image::RgbImage::from_fn(3000, 1000, |x, _| image::Rgb([(x % 256) as u8, 0, 0]))
            .save(&src)
            .unwrap();
        let ph = photo(&src).unwrap();
        assert_eq!(ph.dims, (2048, 683));
        assert_eq!(&ph.webp[..4], b"RIFF");
        assert_eq!(&ph.webp[8..12], b"WEBP");
        assert!(!ph.blurhash.is_empty());
    }

    #[test]
    fn gifs_stay_and_stickers_shrink() {
        let d = tempfile::tempdir().unwrap();
        let src = d.path().join("x.gif");
        image::RgbaImage::from_fn(800, 400, |x, _| image::Rgba([(x % 256) as u8, 0, 0, 128]))
            .save(&src)
            .unwrap();
        assert!(animated(&std::fs::read(&src).unwrap()));
        assert_eq!(still(&src).unwrap().0, (800, 400));
        let st = sticker(&src).unwrap();
        assert!(!animated(&st));
        assert_eq!(image::load_from_memory(&st).unwrap().width(), 512);
        assert!(!animated(&photo(&src).unwrap().webp));
    }
}
