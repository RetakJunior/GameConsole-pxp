const SIZE: usize = 128;
type Color = [u8; 4];

const INK: Color = [27, 30, 37, 255];
const FUR: Color = [250, 248, 242, 255];
const GOLD: Color = [238, 173, 48, 255];
const PINK: Color = [207, 105, 117, 255];
const EYE: Color = [13, 14, 17, 255];
const GLINT: Color = [255, 255, 255, 255];

pub fn pixels() -> Vec<u8> {
    let mut image = vec![0; SIZE * SIZE * 4];
    polygon(
        &mut image,
        &[
            (22.0, 40.0),
            (49.0, 57.0),
            (63.0, 54.0),
            (79.0, 57.0),
            (106.0, 39.0),
            (103.0, 75.0),
            (113.0, 93.0),
            (106.0, 111.0),
            (91.0, 123.0),
            (37.0, 123.0),
            (22.0, 111.0),
            (15.0, 93.0),
            (25.0, 75.0),
        ],
        INK,
    );
    polygon(
        &mut image,
        &[(23.0, 48.0), (44.0, 61.0), (30.0, 75.0)],
        PINK,
    );
    polygon(
        &mut image,
        &[(105.0, 47.0), (84.0, 61.0), (98.0, 75.0)],
        PINK,
    );
    polygon(
        &mut image,
        &[
            (56.0, 55.0),
            (72.0, 55.0),
            (76.0, 72.0),
            (70.0, 88.0),
            (64.0, 96.0),
            (58.0, 88.0),
            (52.0, 72.0),
        ],
        FUR,
    );
    circle(&mut image, 53.0, 94.0, 19.0, FUR);
    circle(&mut image, 75.0, 94.0, 19.0, FUR);
    circle(&mut image, 45.0, 78.0, 12.0, GOLD);
    circle(&mut image, 83.0, 78.0, 12.0, GOLD);
    circle(&mut image, 45.0, 78.0, 8.5, EYE);
    circle(&mut image, 83.0, 78.0, 8.5, EYE);
    circle(&mut image, 42.0, 75.0, 2.0, GLINT);
    circle(&mut image, 80.0, 75.0, 2.0, GLINT);
    polygon(
        &mut image,
        &[(58.0, 94.0), (70.0, 94.0), (64.0, 101.0)],
        PINK,
    );
    image
}

pub fn icon_data() -> eframe::egui::IconData {
    eframe::egui::IconData {
        rgba: pixels(),
        width: SIZE as u32,
        height: SIZE as u32,
    }
}

fn polygon(image: &mut [u8], points: &[(f32, f32)], color: Color) {
    for y in 0..SIZE {
        for x in 0..SIZE {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let mut inside = false;
            let mut previous = points.len() - 1;
            for current in 0..points.len() {
                let (xi, yi) = points[current];
                let (xj, yj) = points[previous];
                if (yi > py) != (yj > py) && px < (xj - xi) * (py - yi) / (yj - yi) + xi {
                    inside = !inside;
                }
                previous = current;
            }
            if inside {
                set_pixel(image, x, y, color);
            }
        }
    }
}

fn circle(image: &mut [u8], cx: f32, cy: f32, radius: f32, color: Color) {
    let radius_squared = radius * radius;
    for y in 0..SIZE {
        for x in 0..SIZE {
            let dx = x as f32 + 0.5 - cx;
            let dy = y as f32 + 0.5 - cy;
            if dx * dx + dy * dy <= radius_squared {
                set_pixel(image, x, y, color);
            }
        }
    }
}

fn set_pixel(image: &mut [u8], x: usize, y: usize, color: Color) {
    let start = (y * SIZE + x) * 4;
    image[start..start + 4].copy_from_slice(&color);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logo_is_a_transparent_square_with_visible_artwork() {
        let image = pixels();
        assert_eq!(image.len(), SIZE * SIZE * 4);
        assert_eq!(&image[0..4], &[0, 0, 0, 0]);
        assert!(image.chunks(4).any(|pixel| pixel == GOLD));
        assert!(image.chunks(4).any(|pixel| pixel == INK));
    }
}
