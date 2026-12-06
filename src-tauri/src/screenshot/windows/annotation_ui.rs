//! Physical layout shared by native controls and hidden rendering fixtures.
use crate::screenshot::model::{PhysicalPoint, PhysicalRect};

// Text exposes three font sizes and five colors.
const MAX_TOOL_PROPERTIES: usize = 8;
pub(super) struct Layout {
    pub rect: PhysicalRect,
    pub cells: Vec<PhysicalRect>,
}
pub(super) fn layout(
    selection: PhysicalRect,
    monitor: PhysicalRect,
    dpi: u32,
    properties: usize,
    avoid: &[PhysicalRect],
) -> Layout {
    let mut cell = ((28 * dpi as i32 + 48) / 96)
        .max(1)
        .min(monitor.right - monitor.left)
        .min(monitor.bottom - monitor.top);
    // Size and anchor the shared action row for its largest set of properties.
    // Toggling a tool only changes how many cells inside that space are used.
    let reserved_properties = properties.max(MAX_TOOL_PROPERTIES);
    // Preserve nominal DIP size whenever rows fit. On exceptionally short/high-DPI
    // displays reduce the cell until every real row is reachable, rather than
    // clamping only the outer rectangle and emitting negative-height controls.
    while cell > 1 {
        let columns = ((monitor.right - monitor.left) / cell).clamp(1, 9) as usize;
        let rows = 9usize.div_ceil(columns) + reserved_properties.div_ceil(columns);
        if cell * rows as i32 <= monitor.bottom - monitor.top {
            break;
        }
        cell -= 1;
    }
    let columns = ((monitor.right - monitor.left) / cell).clamp(1, 9) as usize;
    let action_rows = 9usize.div_ceil(columns);
    let property_rows = properties.div_ceil(columns);
    let width = cell * (9.min(columns).max(properties.min(columns)) as i32);
    let height = (cell * (action_rows + property_rows) as i32).min(monitor.bottom - monitor.top);
    let left = (selection.right - width).clamp(monitor.left, monitor.right - width);
    let reserved_height = (cell * (action_rows + reserved_properties.div_ceil(columns)) as i32)
        .min(monitor.bottom - monitor.top);
    let below = selection.bottom.saturating_add(8);
    let top = if below + reserved_height <= monitor.bottom {
        below
    } else {
        selection.top.saturating_sub(height + 8).max(monitor.top)
    }
    .min(monitor.bottom - height);
    let mut rect = PhysicalRect {
        left,
        top,
        right: left + width,
        bottom: top + height,
    };
    if let Some(a) = avoid.iter().find(|a| a.intersection(rect).is_some()) {
        let candidates = [
            (left, a.top - height - 8),
            (left, a.bottom + 8),
            (a.left - width - 8, top),
            (a.right + 8, top),
            (monitor.left, monitor.top),
            (monitor.right - width, monitor.bottom - height),
        ];
        if let Some((x, y)) = candidates.into_iter().find(|(x, y)| {
            *x >= monitor.left
                && *y >= monitor.top
                && *x + width <= monitor.right
                && *y + height <= monitor.bottom
                && avoid.iter().all(|obstacle| {
                    obstacle
                        .intersection(PhysicalRect {
                            left: *x,
                            top: *y,
                            right: *x + width,
                            bottom: *y + height,
                        })
                        .is_none()
                })
        }) {
            rect = PhysicalRect {
                left: x,
                top: y,
                right: x + width,
                bottom: y + height,
            };
        }
    }
    let cells = (0..9 + properties)
        .map(|i| {
            let (row, col) = if i < 9 {
                (i / columns, i % columns)
            } else {
                (action_rows + (i - 9) / columns, (i - 9) % columns)
            };
            let x = rect.left + col as i32 * cell;
            let y = rect.top + row as i32 * cell;
            PhysicalRect {
                left: x,
                top: y,
                right: x + cell,
                bottom: y + cell,
            }
        })
        .collect();
    Layout { rect, cells }
}
pub(super) fn monitor_for(selection: PhysicalRect, monitors: &[(PhysicalRect, u32)]) -> usize {
    let p = PhysicalPoint {
        x: selection.right - 1,
        y: selection.bottom - 1,
    };
    monitors
        .iter()
        .position(|(r, _)| r.contains(p))
        .unwrap_or(0)
}
fn px(points: i32, dpi: u32) -> i32 {
    ((points * dpi as i32 + 48) / 96).max(1)
}

pub(super) fn status_label_bounds(monitor: PhysicalRect, dpi: u32, editing: bool) -> PhysicalRect {
    PhysicalRect {
        left: monitor.left + px(12, dpi),
        top: monitor.top + px(12, dpi),
        right: (monitor.left + px(if editing { 540 } else { 324 }, dpi)).min(monitor.right),
        bottom: (monitor.top + px(44, dpi)).min(monitor.bottom),
    }
}

pub(super) fn size_badge(
    selection: PhysicalRect,
    monitors: &[(PhysicalRect, u32)],
) -> Option<(usize, PhysicalRect)> {
    let (toolbar_monitor, toolbar_dpi) = monitors[monitor_for(selection, monitors)];
    let toolbar = layout(
        selection,
        toolbar_monitor,
        toolbar_dpi,
        MAX_TOOL_PROPERTIES,
        &[],
    )
    .rect;
    let toolbar_above = toolbar.bottom <= selection.top;
    let corner = PhysicalPoint {
        x: selection.left,
        y: if toolbar_above {
            selection.bottom - 1
        } else {
            selection.top
        },
    };
    let first = monitors
        .iter()
        .position(|(rect, _)| rect.contains(corner))
        .unwrap_or_else(|| monitor_for(selection, monitors));
    monitors
        .iter()
        .enumerate()
        .cycle()
        .skip(first)
        .take(monitors.len())
        .filter(|(_, (monitor, _))| selection.intersection(*monitor).is_some())
        .find_map(|(index, &(monitor, dpi))| {
            let gap = px(6, dpi);
            let width = px(124, dpi).min(monitor.right - monitor.left);
            let height = px(24, dpi).min(monitor.bottom - monitor.top);
            let x = selection.left.clamp(monitor.left, monitor.right - width);
            let y = if toolbar_above {
                selection.bottom - height
            } else {
                selection.top
            }
            .clamp(monitor.top, monitor.bottom - height);
            let above_y = selection.top - gap - height;
            let below_y = selection.bottom + gap;
            let (preferred, alternate) = if toolbar_above {
                (below_y, above_y)
            } else {
                (above_y, below_y)
            };
            let hint = status_label_bounds(monitor, dpi, true);
            let left = selection.left - gap - width;
            let right = selection.right + gap;
            let below_hint = hint.bottom + gap;
            [
                (x, preferred),
                (left, y),
                (left, below_hint),
                (right, y),
                (right, below_hint),
                (x, alternate),
            ]
            .into_iter()
            .map(|(left, top)| PhysicalRect {
                left,
                top,
                right: left + width,
                bottom: top + height,
            })
            .find(|rect| {
                rect.left >= monitor.left
                    && rect.top >= monitor.top
                    && rect.right <= monitor.right
                    && rect.bottom <= monitor.bottom
                    && rect.intersection(toolbar).is_none()
                    && rect.intersection(hint).is_none()
            })
            .map(|rect| (index, rect))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn size_badge_sits_diagonally_opposite_the_toolbar_at_monitor_scale() {
        let left = PhysicalRect {
            left: -1000,
            top: 0,
            right: 0,
            bottom: 800,
        };
        let right = PhysicalRect {
            left: 0,
            top: 0,
            right: 1000,
            bottom: 800,
        };
        let monitors = [(left, 144), (right, 96)];
        let selection = PhysicalRect {
            left: -300,
            top: 160,
            right: 360,
            bottom: 450,
        };
        let (index, badge) = size_badge(selection, &monitors).unwrap();
        assert_eq!(index, 0);
        assert_eq!(badge.left, -300);
        assert_eq!(badge.bottom, 151);
        assert_eq!(badge.right - badge.left, 186);
        for properties in 0..=8 {
            let toolbar = layout(selection, right, 96, properties, &[]).rect;
            assert!(badge.intersection(toolbar).is_none());
        }
        let near_bottom = PhysicalRect {
            bottom: 752,
            ..selection
        };
        let (_, badge) = size_badge(near_bottom, &monitors).unwrap();
        assert_eq!(badge.top, 761);
    }

    #[test]
    fn size_badge_tries_an_outside_side_position_or_hides_when_the_screen_is_full() {
        let monitor = PhysicalRect {
            left: 0,
            top: 0,
            right: 1000,
            bottom: 800,
        };
        let selection = PhysicalRect {
            left: 300,
            right: 900,
            ..monitor
        };
        let (_, badge) = size_badge(selection, &[(monitor, 96)]).unwrap();
        assert_eq!(badge.right, selection.left - 6);
        assert!(badge.intersection(selection).is_none());
        assert!(size_badge(monitor, &[(monitor, 96)]).is_none());
    }

    #[test]
    fn nine_actions_and_property_row_wrap_inside_small_negative_monitor() {
        for dpi in [96, 144, 192] {
            let m = PhysicalRect {
                left: -240,
                top: -300,
                right: 0,
                bottom: 0,
            };
            let s = PhysicalRect {
                left: -220,
                top: -260,
                right: -10,
                bottom: -80,
            };
            let l = layout(s, m, dpi, 8, &[]);
            assert_eq!(l.cells.len(), 17);
            for c in l.cells {
                assert!(
                    c.left >= m.left
                        && c.right <= m.right
                        && c.top >= m.top
                        && c.bottom <= m.bottom
                );
            }
        }
    }
    #[test]
    fn toolbar_avoids_input_when_space_exists() {
        let m = PhysicalRect {
            left: 0,
            top: 0,
            right: 1000,
            bottom: 700,
        };
        let a = PhysicalRect {
            left: 100,
            top: 100,
            right: 600,
            bottom: 500,
        };
        let l = layout(
            a,
            m,
            96,
            8,
            &[PhysicalRect {
                left: 100,
                top: 500,
                right: 600,
                bottom: 700,
            }],
        );
        assert!(l
            .rect
            .intersection(PhysicalRect {
                left: 100,
                top: 500,
                right: 600,
                bottom: 700
            })
            .is_none());
    }
}

#[cfg(test)]
mod short_monitor_regression {
    use super::*;
    #[test]
    fn high_dpi_short_monitor_has_only_positive_reachable_cells() {
        for (w, h, dpi) in [(400, 300, 288), (160, 100, 192), (240, 160, 288)] {
            let m = PhysicalRect {
                left: -w,
                top: -h,
                right: 0,
                bottom: 0,
            };
            let l = layout(m, m, dpi, 8, &[]);
            for c in l.cells {
                assert!(
                    c.right > c.left
                        && c.bottom > c.top
                        && c.left >= m.left
                        && c.top >= m.top
                        && c.right <= m.right
                        && c.bottom <= m.bottom,
                    "unreachable {c:?}"
                );
            }
        }
    }
}
