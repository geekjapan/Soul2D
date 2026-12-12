//! Independent named-mask fixture for the split and recognition checks. No weights or network.
//! Sprite input is Kenney's CC0 Modular character pack. See tools/verify-illustrations.py.
use image::{GrayImage, Luma, Pixel, RgbaImage};
use std::path::{Path, PathBuf};

struct Reference<'a> {
    dir: &'a Path,
    source: RgbaImage,
    owners: GrayImage,
    names: Vec<String>,
}

impl Reference<'_> {
    /// Paint in artist layer order. A faint antialias fringe keeps the lower owner if it covers
    /// less than half the pixel. On transparency even a faint pixel belongs to its first painter.
    fn place(&mut self, part: &str, sprite: &str, left: i32, top: i32, mirror: bool) {
        let path = self.dir.join(format!("{sprite}.png"));
        let pixels = image::open(path).unwrap().into_rgba8();
        self.names.push(part.to_owned());
        for (x, y, &color) in pixels.enumerate_pixels() {
            let x = left + if mirror { (pixels.width() - 1 - x) as i32 } else { x as i32 };
            let y = top + y as i32;
            if color[3] == 0 || x < 0 || y < 0 || x as u32 >= self.source.width() || y as u32 >= self.source.height() {
                continue;
            }
            let owner = self.owners.get_pixel_mut(x as u32, y as u32);
            if color[3] >= 128 || owner[0] == 0 {
                *owner = Luma([self.names.len() as u8]);
            }
            self.source.get_pixel_mut(x as u32, y as u32).blend(&color);
        }
    }
}

fn main() {
    let paths: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    assert_eq!(paths.len(), 2, "usage: split-reference <sprite directory> <new output directory>");
    let output = &paths[1];
    std::fs::create_dir(output).unwrap();
    for (layout, w, h) in [("bust", 248, 300), ("full", 512, 564)] {
        let full = layout == "full";
        let mut scene =
            Reference { dir: &paths[0], source: RgbaImage::new(w, h), owners: GrayImage::new(w, h), names: Vec::new() };
        let cx = (w / 2) as i32;
        let tint = if full { "tint1" } else { "tint4" };
        if full {
            for (suffix, mirror) in [("L", true), ("R", false)] {
                for (role, texture, offset, y) in [
                    ("Shin", "tint1_leg", 8, 361),
                    ("Thigh", "pantsBrown_short", 2, 348),
                    ("Foot", "blackShoe1", 35, 506),
                    ("Hand", "tint1_hand", 192, 301),
                    ("Forearm", "tint1_arm", 60, 189),
                    ("UpperArm", "blueArm_short", 60, 189),
                ] {
                    let width = image::image_dimensions(paths[0].join(format!("{texture}.png"))).unwrap().0 as i32;
                    let left = if mirror { cx - offset - width } else { cx + offset };
                    scene.place(&format!("{role}.{suffix}"), texture, left, y, mirror);
                }
            }
            scene.place("Pelvis", "pantsBrown1", cx - 76, 336, false);
        }
        scene.place("Neck", &format!("{tint}_neck"), cx - 48, 180, false);
        scene.place("Chest", if full { "blueShirt1" } else { "pineShirt1" }, cx - 76, 190, false);
        scene.place("Head", &format!("{tint}_head"), cx - 86, 31, false);
        for (name, x) in [("Eye.L", -46), ("Eye.R", 25)] {
            scene.place(name, if full { "eyeBlue_large" } else { "eyeBlack_large" }, cx + x, 115, false);
        }
        scene.place("Mouth", if full { "mouth_happy" } else { "mouth_glad" }, cx - 17, 155, false);
        scene.place("HairFront", if full { "blackMan5" } else { "brown1Man2" }, cx - 80, 9, false);
        let directory = output.join(layout);
        std::fs::create_dir(&directory).unwrap();
        scene.source.save(directory.join("source.png")).unwrap();
        scene.owners.save(directory.join("owners.png")).unwrap();
        std::fs::write(directory.join("names.json"), serde_json::to_vec(&scene.names).unwrap()).unwrap();
    }
}
