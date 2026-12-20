//! 8-bit RGB PSD v1. Layer records follow the painting order, background first.

use super::Layer;
use crate::psd::{CHANNEL_B, CHANNEL_G, CHANNEL_R, CHANNEL_TRANSPARENCY_MASK, LAYER_FLAG_HIDDEN};

const CHANNELS: [i16; 4] = [CHANNEL_R, CHANNEL_G, CHANNEL_B, CHANNEL_TRANSPARENCY_MASK];

pub(super) fn encode([width, height]: [u32; 2], layers: &[Layer]) -> Result<Vec<u8>, String> {
    let pixels = u64::from(width) * u64::from(height);
    if pixels == 0 || width > 30_000 || height > 30_000 || pixels > crate::psd::Limits::default().max_pixels {
        return Err("invalid portrait PSD canvas size".into());
    }
    if layers.is_empty() || layers.len() > i16::MAX as usize {
        return Err("portrait PSD requires 1 to 32767 layers".into());
    }

    // A negative layer count marks the fourth merged channel as transparency.
    let mut records = (-(layers.len() as i16)).to_be_bytes().to_vec();
    let mut channel_bytes = 0u64;
    let mut bases = Vec::with_capacity(layers.len());
    for (index, layer) in layers.iter().enumerate() {
        let (w, h) = layer.image.dimensions();
        if w == 0 || h == 0 || w > width || h > height || layer.left > width - w || layer.top > height - h {
            return Err(format!("invalid portrait PSD bounds for {:?}", layer.name));
        }
        if layer.name.is_empty() || !layer.name.is_ascii() || layer.name.len() > u8::MAX as usize {
            return Err("portrait PSD layer names must be 1 to 255 ASCII bytes".into());
        }
        let base = super::clip_base(layers, index)?.map(|i| &layers[i]);
        bases.push(base);
        let packets = literal_packets(w, h);
        let channel_length = if packets == 0 {
            2 + w * h
        } else {
            2 + (2 + w + packets) * h
        };
        write_record(&mut records, layer, channel_length, base.is_some());
        channel_bytes += 4 * u64::from(channel_length);
    }

    let mut bytes = b"8BPS".to_vec();
    bytes.extend(1u16.to_be_bytes());
    bytes.extend([0; 6]);
    bytes.extend(4u16.to_be_bytes());
    bytes.extend(height.to_be_bytes());
    bytes.extend(width.to_be_bytes());
    bytes.extend(8u16.to_be_bytes());
    bytes.extend(3u16.to_be_bytes());
    bytes.extend([0; 4]); // Empty color mode data for RGB.
    write_resolution(&mut bytes);

    // Four equal-length channels keep the layer info even, as PSD requires.
    let info_len = records.len() as u64 + channel_bytes;
    let section_len = 4 + info_len + 4;
    let remaining = 4 + section_len + 2 + 4 * pixels;
    if bytes.len() as u64 + remaining > crate::MAX_PSD_BYTES {
        return Err("portrait PSD exceeds the file size limit".into());
    }
    bytes
        .try_reserve_exact(remaining as usize)
        .map_err(|_| "cannot allocate portrait PSD")?;
    bytes.extend((section_len as u32).to_be_bytes());
    bytes.extend((info_len as u32).to_be_bytes());
    bytes.extend(records);
    for layer in layers {
        for channel in 0..4 {
            write_channel(&mut bytes, layer, channel);
        }
    }
    bytes.extend([0; 4]); // No global layer mask.
    bytes.extend([0; 2]); // Raw merged image.
    write_merged(&mut bytes, width, pixels as usize, layers, &bases);
    Ok(bytes)
}

// Cubism reads consecutive raw planes, while Pillow rounds each one up to an
// even offset. For odd areas, an odd number of PackBits literal packets per
// row gives an even length with no padding. Each packet holds 1..=128 bytes.
fn literal_packets(width: u32, height: u32) -> u32 {
    if width * height % 2 == 0 {
        0
    } else {
        width.div_ceil(128) | 1
    }
}

fn write_channel(bytes: &mut Vec<u8>, layer: &Layer, channel: usize) {
    let (w, h) = layer.image.dimensions();
    let packets = literal_packets(w, h);
    let mut samples = layer.image.pixels().map(|pixel| pixel[channel]);
    if packets == 0 {
        bytes.extend(0u16.to_be_bytes());
        bytes.extend(samples);
        return;
    }
    bytes.extend(1u16.to_be_bytes()); // PackBits, with a byte count for each row.
    for _ in 0..h {
        bytes.extend(((w + packets) as u16).to_be_bytes());
    }
    for _ in 0..h {
        for index in 0..packets {
            let count = w / packets + u32::from(index < w % packets);
            bytes.push((count - 1) as u8);
            bytes.extend(samples.by_ref().take(count as usize));
        }
    }
}

fn write_resolution(bytes: &mut Vec<u8>) {
    // Cubism Editor 5.3 expects a resource signature even when no metadata is needed.
    bytes.extend(28u32.to_be_bytes()); // One resource with a 12-byte header.
    bytes.extend(b"8BIM");
    bytes.extend(1005u16.to_be_bytes()); // ResolutionInfo
    bytes.extend([0; 2]); // Padded empty Pascal name.
    bytes.extend(16u32.to_be_bytes());
    for _ in 0..2 {
        bytes.extend((72u32 << 16).to_be_bytes()); // 16.16 pixels per inch.
        bytes.extend(1u16.to_be_bytes()); // Display resolution in pixels per inch.
        bytes.extend(1u16.to_be_bytes()); // Display dimensions in inches.
    }
}

fn write_record(bytes: &mut Vec<u8>, layer: &Layer, channel_length: u32, clipped: bool) {
    let (w, h) = layer.image.dimensions();
    for edge in [layer.top, layer.left, layer.top + h, layer.left + w] {
        bytes.extend(edge.to_be_bytes());
    }
    bytes.extend(4u16.to_be_bytes());
    for id in CHANNELS {
        bytes.extend(id.to_be_bytes());
        bytes.extend(channel_length.to_be_bytes());
    }
    bytes.extend(b"8BIMnorm");
    let flags = if layer.visible { 0 } else { LAYER_FLAG_HIDDEN };
    bytes.extend([255, u8::from(clipped), flags, 0]);

    let name_len = layer.name.len() + 1;
    let padded = name_len.next_multiple_of(4);
    bytes.extend((8 + padded as u32).to_be_bytes());
    bytes.extend([0; 8]); // No layer mask or blending ranges.
    bytes.push(layer.name.len() as u8);
    bytes.extend(layer.name.as_bytes());
    bytes.resize(bytes.len() + padded - name_len, 0);
}

fn write_merged(bytes: &mut Vec<u8>, width: u32, pixels: usize, layers: &[Layer], bases: &[Option<&Layer>]) {
    // PSD stores merged RGB over white and alpha over transparent. Editable layers keep straight RGB.
    let start = bytes.len();
    bytes.resize(start + 3 * pixels, 255);
    bytes.resize(start + 4 * pixels, 0);
    for (layer, base) in layers.iter().zip(bases).filter(|(layer, _)| layer.visible) {
        for (x, y, pixel) in layer.image.enumerate_pixels() {
            let [r, g, b, a] = pixel.0;
            if a == 0 {
                continue;
            }
            let (u, v) = (layer.left + x, layer.top + y);
            if let Some(base) = base {
                let b = base.image.get_pixel_checked(u.wrapping_sub(base.left), v.wrapping_sub(base.top));
                if !base.visible || b.is_none_or(|p| p[3] < 128) {
                    continue;
                }
            }
            let alpha = u16::from(a);
            let offset = (v * width + u) as usize;
            for (channel, source) in [r, g, b, 255].into_iter().enumerate() {
                let dest = &mut bytes[start + channel * pixels + offset];
                let sum = u16::from(source) * alpha + u16::from(*dest) * (255 - alpha);
                *dest = ((sum + 127) / 255) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{encode, Layer};
    use crate::{model_import, psd};
    use image::{Rgba, RgbaImage};

    fn layer(name: &str, left: u32, color: [u8; 4], visible: bool) -> Layer {
        Layer {
            name: name.into(),
            left,
            top: 1,
            image: RgbaImage::from_pixel(2, 1, Rgba(color)),
            visible,
        }
    }

    #[test]
    fn editable_layers_and_merged_preview_keep_order_offsets_and_transparency() {
        let mut eye = RgbaImage::from_pixel(2, 2, Rgba([240, 72, 30, 85]));
        eye.put_pixel(0, 0, Rgba([19, 51, 67, 255]));
        eye.put_pixel(1, 0, Rgba([22, 33, 44, 0]));
        let layers = [
            layer("face", 0, [15, 90, 195, 153], true),
            Layer {
                name: "eye.L".into(),
                left: 1,
                top: 0,
                image: eye,
                visible: true,
            },
            layer("eye.L.closed", 1, [1, 2, 3, 255], false),
        ];
        let bytes = encode([3, 2], &layers).unwrap();
        let limits = psd::Limits::default();
        let doc = psd::parse(&bytes, &limits).unwrap();
        assert_eq!((doc.width, doc.height, doc.channels), (3, 2, 4));
        assert!(doc.has_transparency_mask);
        assert_eq!(doc.layers.len(), layers.len());
        for (i, (read, original)) in doc.layers.iter().zip(&layers).enumerate() {
            assert_eq!(read.name, original.name);
            assert_eq!(read.visible(), original.visible);
            assert_eq!((read.left, read.top), (original.left as i32, original.top as i32));
            assert_eq!((read.width(), read.height()), original.image.dimensions());
            assert_eq!(&doc.layer_rgba(i).unwrap(), original.image.as_raw());
        }

        let imported = model_import::import_psd(&bytes, &Default::default(), &limits).unwrap();
        let parts = &imported.model["nodes"]["children"];
        assert_eq!(parts[0]["name"], "face");
        assert_eq!(parts[1]["name"], "eye.L");
        assert_eq!(parts[0]["transform"]["trans"], serde_json::json!([0.0, 0.5, 0.0]));
        assert_eq!(parts[1]["transform"]["trans"], serde_json::json!([1.0, 0.0, 0.0]));
        assert_eq!(parts[1]["zsort"], 2.0);
        assert_eq!(parts[0]["zsort"], 3.0);
        assert_eq!(parts[2]["psdLayerPath"], "/eye.L.closed");
        assert_eq!(parts[2]["enabled"], false);

        let merged = [
            0, 0, 255, 19, 255, 111, 154, 250, 255, 51, 255, 156, 128, 194, 255, 67, 255, 219, 156, 180, 0, 255, 0,
            153, 187, 85,
        ];
        let resources_len = u32::from_be_bytes(bytes[30..34].try_into().unwrap()) as usize;
        let section = 34 + resources_len;
        let section_len = u32::from_be_bytes(bytes[section..section + 4].try_into().unwrap()) as usize;
        assert_eq!(&bytes[section + 4 + section_len..], &merged);
    }

    #[test]
    fn retain_the_iris_for_editing_but_clip_it_to_the_sclera_at_rest() {
        let mut iris = layer("Iris.R", 0, [18, 130, 64, 255], true);
        iris.image = RgbaImage::from_pixel(3, 1, Rgba([18, 130, 64, 255]));
        let layers = [layer("Sclera.R", 1, [235, 221, 213, 255], true), iris];
        let bytes = encode([3, 2], &layers).unwrap();
        let limits = psd::Limits::default();
        let doc = psd::parse(&bytes, &limits).unwrap();
        assert!(!doc.layers[0].clipped);
        assert!(doc.layers[1].clipped);
        assert_eq!(doc.layer_rgba(1).unwrap(), layers[1].image.as_raw().as_slice());
        // A three-pixel row is one four-byte packet with no trailing pad byte.
        let channels = &doc.layers[1].channels;
        assert!(channels.iter().all(|c| c.length == 8));
        assert!(channels.windows(2).all(|pair| pair[0].offset + 8 == pair[1].offset));
        for (channel, sample) in channels.iter().zip([18, 130, 64, 255]) {
            assert_eq!(
                &bytes[channel.offset..channel.offset + 8],
                &[0, 1, 0, 4, 2, sample, sample, sample]
            );
        }
        let imported = model_import::import_psd(&bytes, &Default::default(), &limits).unwrap();
        let parts = &imported.model["nodes"]["children"];
        assert_eq!(parts[1]["masks"][0]["source"], parts[0]["uuid"]);
        assert_eq!(&bytes[bytes.len() - 6..], &[0, 0, 0, 0, 255, 255]);
    }

    #[test]
    fn odd_scanlines_round_trip_across_packbits_boundaries_followed_by_raw_planes() {
        for width in [1, 3, 127, 129, 255, 257, 385, 971, 29_999] {
            let mut odd = layer("odd", 0, [0; 4], true);
            odd.image = RgbaImage::from_fn(width, 3, |x, y| Rgba([x as u8, (x >> 8) as u8, y as u8, 255]));
            let layers = [odd, layer("even", 0, [10, 20, 30, 40], true)];
            let bytes = encode([width.max(2), 4], &layers).unwrap();
            let doc = psd::parse(&bytes, &psd::Limits::default()).unwrap();
            for (index, original) in layers.iter().enumerate() {
                assert_eq!(&doc.layer_rgba(index).unwrap(), original.image.as_raw());
                for plane in &doc.layers[index].channels {
                    assert_eq!(plane.offset % 2, 0);
                    assert_eq!(plane.length % 2, 0);
                    assert_eq!(bytes[plane.offset + 1], u8::from(index == 0));
                }
            }
        }
    }

    #[test]
    fn cubism_can_read_the_resolution_resource_before_the_layer_records() {
        let bytes = encode([2, 2], &[layer("face", 0, [1; 4], true)]).unwrap();
        assert_eq!(&bytes[26..34], &[0, 0, 0, 0, 0, 0, 0, 28]);
        assert_eq!(&bytes[34..46], b"8BIM\x03\xed\0\0\0\0\0\x10");
        assert_eq!(&bytes[46..54], &[0, 72, 0, 0, 0, 1, 0, 1]);
        assert_eq!(&bytes[54..62], &bytes[46..54]);
        assert_eq!(&bytes[70..72], &(-1i16).to_be_bytes());
    }

    #[test]
    fn rejects_invalid_canvas_layer_bounds_and_names() {
        let mut layers = [layer("face", 0, [1; 4], true)];
        assert!(encode([0, 2], &layers).is_err());
        assert!(encode([30_000, 30_000], &layers).is_err());
        assert!(encode([2, 2], &[]).is_err());
        layers[0].left = u32::MAX;
        assert!(encode([2, 2], &layers).is_err());
        layers[0].left = 0;
        layers[0].name = "x".repeat(256);
        assert!(encode([2, 2], &layers).is_err());
    }
}
