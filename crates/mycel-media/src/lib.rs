//! Media blobs (DESIGN.md §8): chunked file encryption and photo preparation.

use anyhow::{Result, anyhow};
use chacha20poly1305::aead::stream::{DecryptorBE32, EncryptorBE32};
use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{ChaCha20Poly1305, KeyInit, XChaCha20Poly1305};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, imageops::FilterType};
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

pub const MAX_AVATAR_INPUT: usize = 8 * 1024 * 1024;
pub const MAX_AVATAR_THUMB: usize = 18 * 1024;
const AVATAR_SIZE: u32 = 160;

/// Normalize a chosen picture before it reaches a chat or a database. A
/// centered square, upright, EXIF/GPS stripped, never SVG or an animation.
pub fn avatar_thumb(bytes: &[u8]) -> Result<Vec<u8>> {
    anyhow::ensure!(
        !bytes.is_empty() && bytes.len() <= MAX_AVATAR_INPUT,
        "Выберите изображение до 8 МБ"
    );
    let format = image::guess_format(bytes).map_err(|_| anyhow!("Не удалось прочитать фото"))?;
    anyhow::ensure!(
        matches!(
            format,
            ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::WebP
        ) && !animated(bytes),
        "Подойдут неподвижные JPEG, PNG и WebP"
    );
    let mut reader = ImageReader::with_format(std::io::Cursor::new(bytes), format);
    let mut limits = Limits::default();
    limits.max_image_width = Some(8_192);
    limits.max_image_height = Some(8_192);
    limits.max_alloc = Some(96 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    let (width, height) = decoder.dimensions();
    anyhow::ensure!(
        width > 0 && height > 0 && u64::from(width) * u64::from(height) <= 20_000_000,
        "Фото больше 20 Мп. Выберите уменьшенную копию"
    );
    let orientation = decoder.orientation()?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    let rgba = image
        .resize_to_fill(AVATAR_SIZE, AVATAR_SIZE, FilterType::Lanczos3)
        .to_rgba8();
    let encoder = webp::Encoder::from_rgba(rgba.as_raw(), AVATAR_SIZE, AVATAR_SIZE);
    for quality in [82.0, 68.0, 52.0, 38.0] {
        let data = encoder.encode(quality).to_vec();
        if data.len() <= MAX_AVATAR_THUMB {
            return Ok(data);
        }
    }
    anyhow::bail!("Фото не удалось уменьшить. Выберите другое изображение")
}

/// Validation for the compact binary profile event. Don't let a peer supply
/// arbitrary formats, URLs, animation, original photos, or a huge decode.
pub fn validate_avatar_thumb(bytes: &[u8]) -> Result<()> {
    anyhow::ensure!(
        !bytes.is_empty()
            && bytes.len() <= MAX_AVATAR_THUMB
            && image::guess_format(bytes)? == ImageFormat::WebP
            && !animated(bytes),
        "invalid avatar thumbnail"
    );
    let mut reader = ImageReader::with_format(std::io::Cursor::new(bytes), ImageFormat::WebP);
    let mut limits = Limits::default();
    limits.max_image_width = Some(AVATAR_SIZE);
    limits.max_image_height = Some(AVATAR_SIZE);
    limits.max_alloc = Some(1024 * 1024);
    reader.limits(limits);
    let decoder = reader.into_decoder()?;
    anyhow::ensure!(
        decoder.dimensions() == (AVATAR_SIZE, AVATAR_SIZE),
        "invalid avatar size"
    );
    DynamicImage::from_decoder(decoder)?;
    Ok(())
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

#[cfg(test)]
mod avatar_tests {
    use super::*;
    use image::{ImageBuffer, Rgb};

    fn format(format: ImageFormat) -> Vec<u8> {
        let image = DynamicImage::ImageRgb8(ImageBuffer::from_fn(480, 240, |x, _| {
            if x < 120 {
                Rgb([245, 5, 0])
            } else if x >= 360 {
                Rgb([255, 245, 0])
            } else {
                Rgb([11, 76, 207])
            }
        }));
        let mut buf = std::io::Cursor::new(Vec::new());
        image.write_to(&mut buf, format).unwrap();
        buf.into_inner()
    }

    #[test]
    fn portraits_square_without_surplus_source_data() {
        for typ in [ImageFormat::Jpeg, ImageFormat::Png, ImageFormat::WebP] {
            let src = format(typ);
            let raw = avatar_thumb(&src).unwrap();
            validate_avatar_thumb(&raw).unwrap();
            assert!(raw.len() <= MAX_AVATAR_THUMB);
            let pix = image::load_from_memory(&raw).unwrap().to_rgb8();
            assert_eq!(pix.dimensions(), (160, 160));
            let [r, g, b] = pix.get_pixel(65, 78).0;
            assert!(r < 30 && g > 60 && b > 180);
        }
    }

    #[test]
    fn rejects_unsupported_or_oversized_avatars() {
        assert!(avatar_thumb(b"").is_err());
        assert!(avatar_thumb(b"<svg xmlns='http://www.w3.org/2000/svg'/>").is_err());
        assert!(avatar_thumb(&vec![0; MAX_AVATAR_INPUT + 1]).is_err());
        assert!(validate_avatar_thumb(&format(ImageFormat::Png)).is_err());
        assert!(validate_avatar_thumb(&format(ImageFormat::WebP)).is_err());
    }
}
