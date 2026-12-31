// Silhouette of the LX AMD hippo on a 64 by 64 grid.
pub const VIEWBOX_W: f32 = 64.0;
pub const VIEWBOX_H: f32 = 64.0;
pub const STROKE_MITER_LIMIT: f32 = 8.0;

pub const OUTLINE_POLY: &[(f32, f32)] = &[
    (11.0, 23.0),
    (9.0, 19.0),
    (9.0, 14.0),
    (12.0, 10.0),
    (17.0, 10.0),
    (22.0, 15.0),
    (42.0, 15.0),
    (47.0, 10.0),
    (52.0, 10.0),
    (55.0, 14.0),
    (55.0, 19.0),
    (53.0, 24.0),
    (58.0, 35.0),
    (56.0, 45.0),
    (50.0, 51.0),
    (39.0, 55.0),
    (25.0, 55.0),
    (14.0, 51.0),
    (8.0, 45.0),
    (6.0, 35.0),
    (11.0, 23.0),
];
pub const SOLID_POLY: &[(f32, f32)] = OUTLINE_POLY;
