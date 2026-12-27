use kova_screen_core::{Bitmap, PixelFormat, Point, Rect};

use super::MIN_SELECTION;

const HANDLE_RADIUS: i32 = 6;

#[derive(Clone, Copy)]
pub(super) struct Adjustment {
    rect: Rect,
    pointer: Point,
    horizontal: i32,
    vertical: i32,
}

impl Adjustment {
    pub(super) fn hit(rect: Rect, pointer: Point) -> Option<Self> {
        if pointer.x < rect.x - HANDLE_RADIUS
            || pointer.x > rect.right() + HANDLE_RADIUS
            || pointer.y < rect.y - HANDLE_RADIUS
            || pointer.y > rect.bottom() + HANDLE_RADIUS
        {
            return None;
        }
        let edge = |value: i32, low: i32, high: i32| {
            let near_low = (value - low).abs();
            let near_high = (value - high).abs();
            if near_low <= HANDLE_RADIUS && near_low <= near_high {
                -1
            } else if near_high <= HANDLE_RADIUS {
                1
            } else {
                0
            }
        };
        Some(Self {
            rect,
            pointer,
            horizontal: edge(pointer.x, rect.x, rect.right()),
            vertical: edge(pointer.y, rect.y, rect.bottom()),
        })
    }

    pub(super) fn apply(self, pointer: Point, width: i32, height: i32) -> Rect {
        let dx = pointer.x - self.pointer.x;
        let dy = pointer.y - self.pointer.y;
        if self.horizontal == 0 && self.vertical == 0 {
            return move_region(self.rect, dx, dy, width, height);
        }
        let (mut left, mut top) = (self.rect.x, self.rect.y);
        let (mut right, mut bottom) = (self.rect.right(), self.rect.bottom());
        let minimum = MIN_SELECTION as i32;
        if self.horizontal < 0 {
            left = (left + dx).clamp(0, right - minimum);
        } else if self.horizontal > 0 {
            right = (right + dx).clamp(left + minimum, width);
        }
        if self.vertical < 0 {
            top = (top + dy).clamp(0, bottom - minimum);
        } else if self.vertical > 0 {
            bottom = (bottom + dy).clamp(top + minimum, height);
        }
        Rect::from_corners(Point::new(left, top), Point::new(right, bottom))
    }
}

pub(super) fn move_region(rect: Rect, dx: i32, dy: i32, width: i32, height: i32) -> Rect {
    Rect::new(
        (rect.x + dx).clamp(0, (width - rect.width as i32).max(0)),
        (rect.y + dy).clamp(0, (height - rect.height as i32).max(0)),
        rect.width,
        rect.height,
    )
}

pub(super) fn pixel_hex(bitmap: &Bitmap, point: Point) -> Option<String> {
    if point.x < 0
        || point.y < 0
        || point.x as u32 >= bitmap.width()
        || point.y as u32 >= bitmap.height()
    {
        return None;
    }
    let offset = point.y as usize * bitmap.stride() + point.x as usize * 4;
    let pixel = &bitmap.data()[offset..offset + 4];
    let (red, blue) = match bitmap.format() {
        PixelFormat::Bgra8 => (pixel[2], pixel[0]),
        PixelFormat::Rgba8 => (pixel[0], pixel[2]),
    };
    Some(format!("#{red:02X}{:02X}{blue:02X}", pixel[1]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moving_preserves_extent_and_stops_at_each_desktop_edge() {
        let rect = Rect::new(20, 30, 40, 50);
        let adjustment = Adjustment::hit(rect, Point::new(40, 50)).unwrap();
        assert_eq!(
            adjustment.apply(Point::new(-100, -100), 200, 150),
            Rect::new(0, 0, 40, 50)
        );
        assert_eq!(
            adjustment.apply(Point::new(300, 300), 200, 150),
            Rect::new(160, 100, 40, 50)
        );
        assert_eq!(
            adjustment.apply(Point::new(50, 60), 200, 150),
            Rect::new(30, 40, 40, 50)
        );
    }

    #[test]
    fn all_edges_and_corners_resize_without_crossing_the_opposite_edge() {
        let rect = Rect::new(20, 30, 40, 50);
        for x in [20, 40, 60] {
            for y in [30, 55, 80] {
                if x == 40 && y == 55 {
                    continue;
                }
                let adjustment = Adjustment::hit(rect, Point::new(x, y)).unwrap();
                for destination in [Point::new(0, 0), Point::new(200, 150)] {
                    let resized = adjustment.apply(destination, 200, 150);
                    assert!(resized.width >= MIN_SELECTION && resized.height >= MIN_SELECTION);
                    assert!(resized.x >= 0 && resized.y >= 0);
                    assert!(resized.right() <= 200 && resized.bottom() <= 150);
                    if x == 20 {
                        assert_eq!(resized.right(), rect.right());
                    }
                    if x == 60 {
                        assert_eq!(resized.x, rect.x);
                    }
                    if y == 30 {
                        assert_eq!(resized.bottom(), rect.bottom());
                    }
                    if y == 80 {
                        assert_eq!(resized.y, rect.y);
                    }
                }
            }
        }
        assert!(Adjustment::hit(rect, Point::new(0, 0)).is_none());
    }

    #[test]
    fn small_regions_choose_the_nearest_resize_edge() {
        let rect = Rect::new(10, 10, 4, 4);
        let adjustment = Adjustment::hit(rect, Point::new(14, 14)).unwrap();
        assert_eq!(
            adjustment.apply(Point::new(24, 24), 100, 100),
            Rect::new(10, 10, 14, 14)
        );
    }

    #[test]
    fn hex_reads_exact_rgb_channels_and_rejects_outside_pixels() {
        for (format, bytes) in [
            (
                PixelFormat::Bgra8,
                vec![0x56, 0x34, 0x12, 0xff, 0xef, 0xcd, 0xab, 0xff],
            ),
            (
                PixelFormat::Rgba8,
                vec![0x12, 0x34, 0x56, 0xff, 0xab, 0xcd, 0xef, 0xff],
            ),
        ] {
            let bitmap = Bitmap::from_raw(1, 2, format, bytes).unwrap();
            assert_eq!(
                pixel_hex(&bitmap, Point::new(0, 0)).as_deref(),
                Some("#123456")
            );
            assert_eq!(
                pixel_hex(&bitmap, Point::new(0, 1)).as_deref(),
                Some("#ABCDEF")
            );
            for point in [
                Point::new(-1, 0),
                Point::new(1, 0),
                Point::new(0, -1),
                Point::new(0, 2),
            ] {
                assert_eq!(pixel_hex(&bitmap, point), None);
            }
        }
    }
}
