use fast_image_resize::{
    PixelType, Resizer,
    images::{Image, ImageRef},
};
use image::{
    DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, RgbaImage,
    codecs::jpeg::JpegEncoder, metadata::Orientation,
};
use std::io::{self, Cursor};

pub const MAX_INPUT: usize = 16 * 1024 * 1024;
const MAX_SIDE: u32 = 16_384;
const MAX_PIXELS: u64 = 32 * 1024 * 1024;
const MAX_THUMB: u32 = 512;
const JPEG_QUALITY: u8 = 80;

/// A still picture that fits `edge`, upright, without the source's metadata: JPEG, or PNG when
/// part of it is transparent. An animation gives its first frame.
pub fn thumbnail(bytes: &[u8], edge: u32) -> io::Result<Vec<u8>> {
    let invalid = |msg| io::Error::new(io::ErrorKind::InvalidData, msg);
    if bytes.len() > MAX_INPUT || !(1..=MAX_THUMB).contains(&edge) {
        return Err(invalid("input limit exceeded"));
    }
    let format = image::guess_format(bytes).map_err(io::Error::other)?;
    if !matches!(
        format,
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP | ImageFormat::Gif
    ) {
        return Err(invalid("unsupported image"));
    }
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(160 * 1024 * 1024);
    reader.limits(limits);
    // Check dimensions from the header before constructing the full decoder (WebP in particular).
    let (w, h) = ImageReader::with_format(Cursor::new(bytes), format)
        .into_dimensions()
        .map_err(io::Error::other)?;
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE || u64::from(w) * u64::from(h) > MAX_PIXELS
    {
        return Err(invalid("decoded dimensions exceed limit"));
    }
    let mut decoder = reader.into_decoder().map_err(io::Error::other)?;
    if decoder.total_bytes() > 160 * 1024 * 1024 {
        return Err(invalid("decoded allocation exceeds limit"));
    }
    // Damaged metadata must not cost the picture.
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let rgba = DynamicImage::from_decoder(decoder)
        .map_err(io::Error::other)?
        .into_rgba8();
    let longest = w.max(h);
    let scale = edge.min(longest);
    let width = (w * scale / longest).max(1);
    let height = (h * scale / longest).max(1);
    let src = ImageRef::new(w, h, rgba.as_raw(), PixelType::U8x4).map_err(io::Error::other)?;
    let mut dst = Image::new(width, height, PixelType::U8x4);
    Resizer::new()
        .resize(&src, &mut dst, None)
        .map_err(io::Error::other)?;
    let resized = RgbaImage::from_raw(width, height, dst.into_vec())
        .ok_or_else(|| invalid("invalid resize output"))?;
    // The limits are the same for both sides, so turning after the resize gives the same picture
    // as turning before it, without a second full-size copy.
    let mut still = DynamicImage::ImageRgba8(resized);
    still.apply_orientation(orientation);
    let transparent = still.to_rgba8().pixels().any(|pixel| pixel.0[3] != u8::MAX);
    let mut out = Cursor::new(Vec::new());
    if transparent {
        still.write_to(&mut out, ImageFormat::Png)
    } else {
        still
            .to_rgb8()
            .write_with_encoder(JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY))
    }
    .map_err(io::Error::other)?;
    Ok(out.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{
        Delay, ExtendedColorType, Frame, GenericImageView, ImageEncoder, Rgb, RgbImage, Rgba,
        codecs::{gif::GifEncoder, webp::WebPEncoder},
    };

    const RED: [u8; 3] = [220, 30, 30];
    const BLUE: [u8; 3] = [30, 30, 220];
    const GREEN: [u8; 3] = [30, 200, 30];

    fn encoded(image: impl Into<DynamicImage>, format: ImageFormat) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        image.into().write_to(&mut out, format).unwrap();
        out.into_inner()
    }

    fn decoded(bytes: &[u8], format: ImageFormat) -> DynamicImage {
        assert_eq!(image::guess_format(bytes).unwrap(), format);
        image::load_from_memory(bytes).unwrap()
    }

    fn is_near(image: &DynamicImage, x: u32, y: u32, colour: [u8; 3]) -> bool {
        let pixel = image.get_pixel(x, y).0;
        pixel
            .iter()
            .zip(colour)
            .all(|(have, want)| have.abs_diff(want) < 40)
    }

    #[test]
    fn thumbnails_preserve_aspect_and_reject_invalid_images() {
        for format in [
            ImageFormat::Png,
            ImageFormat::Jpeg,
            ImageFormat::WebP,
            ImageFormat::Gif,
        ] {
            let source = encoded(RgbImage::new(40, 20), format);
            let still = thumbnail(&source, 10).unwrap();
            assert_eq!(decoded(&still, ImageFormat::Jpeg).dimensions(), (10, 5));
        }
        let large = encoded(RgbImage::new(MAX_SIDE + 1, 1), ImageFormat::Png);
        assert!(thumbnail(&large, MAX_THUMB).is_err());
        assert!(thumbnail(b"invalid", 12).is_err());
        assert!(thumbnail(&vec![0; MAX_INPUT + 1], 12).is_err());
        let mut huge_gif = encoded(RgbImage::new(8, 8), ImageFormat::Gif);
        huge_gif[6..10].copy_from_slice(&[0xff; 4]);
        assert!(thumbnail(&huge_gif, 12).is_err());
        let gif = encoded(RgbImage::new(64, 64), ImageFormat::Gif);
        assert!(thumbnail(&gif[..20], 12).is_err());
    }

    /// EXIF with nothing but an orientation tag.
    fn exif(orientation: u8) -> Vec<u8> {
        let mut tiff = b"II*\0\x08\0\0\0\x01\0".to_vec();
        tiff.extend([0x12, 0x01, 3, 0, 1, 0, 0, 0, orientation, 0, 0, 0]);
        tiff.extend([0; 4]);
        tiff
    }

    #[test]
    fn photos_are_upright_for_every_exif_orientation() {
        // Upright: 120 x 80 with red at the top left, blue at the top right, green below.
        let upright = RgbImage::from_fn(120, 80, |x, y| {
            Rgb(match (x < 60, y < 40) {
                (true, true) => RED,
                (false, true) => BLUE,
                _ => GREEN,
            })
        });
        for value in 1..=8 {
            // Store the picture the way a camera held at that angle does.
            let mut stored = DynamicImage::from(upright.clone());
            stored.apply_orientation(match value {
                6 => Orientation::Rotate270,
                8 => Orientation::Rotate90,
                other => Orientation::from_exif(other).unwrap(),
            });
            let mut jpeg = Vec::new();
            let mut encoder = JpegEncoder::new_with_quality(&mut jpeg, 95);
            encoder.set_exif_metadata(exif(value)).unwrap();
            stored.write_with_encoder(encoder).unwrap();

            let still = decoded(&thumbnail(&jpeg, 60).unwrap(), ImageFormat::Jpeg);
            assert_eq!(still.dimensions(), (60, 40), "orientation {value}");
            for (x, y, colour) in [(8, 8, RED), (52, 8, BLUE), (8, 32, GREEN), (52, 32, GREEN)] {
                assert!(is_near(&still, x, y, colour), "orientation {value}");
            }
        }
    }

    #[test]
    fn metadata_is_not_copied_and_damaged_metadata_is_ignored() {
        for metadata in [exif(6), exif(200), b"II*\0\xff\xff\xff\xff".to_vec()] {
            let mut jpeg = Vec::new();
            let mut encoder = JpegEncoder::new(&mut jpeg);
            encoder.set_exif_metadata(metadata).unwrap();
            RgbImage::new(40, 20).write_with_encoder(encoder).unwrap();
            assert!(jpeg.windows(4).any(|w| w == b"Exif"));
            let still = thumbnail(&jpeg, 10).unwrap();
            assert!(!still.windows(4).any(|w| w == b"Exif"));
        }
    }

    #[test]
    fn animations_give_their_first_frame() {
        let frame = |colour: [u8; 3]| RgbImage::from_pixel(32, 16, Rgb(colour));
        let mut gif = Vec::new();
        {
            let mut encoder = GifEncoder::new(&mut gif);
            for colour in [RED, BLUE] {
                let image = DynamicImage::from(frame(colour)).into_rgba8();
                let delay = Delay::from_numer_denom_ms(100, 1);
                encoder
                    .encode_frame(Frame::from_parts(image, 0, 0, delay))
                    .unwrap();
            }
        }
        for animation in [gif, animated_webp(&[frame(RED), frame(BLUE)])] {
            let still = decoded(&thumbnail(&animation, 16).unwrap(), ImageFormat::Jpeg);
            assert_eq!(still.dimensions(), (16, 8));
            assert!(is_near(&still, 8, 4, RED));
        }
    }

    fn animated_webp(frames: &[RgbImage]) -> Vec<u8> {
        fn chunk(name: &[u8; 4], data: &[u8]) -> Vec<u8> {
            let mut out = name.to_vec();
            out.extend((data.len() as u32).to_le_bytes());
            out.extend(data);
            out.resize(out.len().next_multiple_of(2), 0);
            out
        }
        let u24 = |n: u32| n.to_le_bytes()[..3].to_vec();
        let (w, h) = frames[0].dimensions();
        let size = [u24(w - 1), u24(h - 1)].concat();
        let mut body = chunk(b"VP8X", &[vec![2, 0, 0, 0], size.clone()].concat());
        body.extend(chunk(b"ANIM", &[0; 6]));
        for frame in frames {
            let mut still = Vec::new();
            WebPEncoder::new_lossless(&mut still)
                .write_image(frame, w, h, ExtendedColorType::Rgb8)
                .unwrap();
            // What follows the RIFF header is the picture's own chunk.
            let head = [vec![0; 6], size.clone(), u24(100), vec![0]].concat();
            body.extend(chunk(b"ANMF", &[&head, &still[12..]].concat()));
        }
        chunk(b"RIFF", &[b"WEBP".as_slice(), &body].concat())
    }

    #[test]
    fn only_transparent_pictures_are_stored_as_png() {
        let mut image = RgbaImage::from_pixel(40, 40, Rgba([200, 120, 40, 255]));
        let opaque = thumbnail(&encoded(image.clone(), ImageFormat::Png), 20).unwrap();
        assert!(is_near(
            &decoded(&opaque, ImageFormat::Jpeg),
            10,
            10,
            [200, 120, 40]
        ));
        for x in 0..20 {
            for y in 0..40 {
                image.put_pixel(x, y, Rgba([0; 4]));
            }
        }
        let see_through = thumbnail(&encoded(image, ImageFormat::Png), 20).unwrap();
        let see_through = decoded(&see_through, ImageFormat::Png);
        assert_eq!(see_through.get_pixel(2, 10).0[3], 0);
        assert_eq!(see_through.get_pixel(17, 10).0[3], 255);
    }
}
