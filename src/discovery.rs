use crate::maps::{Catalog, Result};
type Point = [f64; 2]; // lon, lat
pub type Matches = Vec<(String, String)>;

pub fn valid([x, y]: Point) -> bool {
    (-180.0..=180.).contains(&x) && (-90.0..=90.).contains(&y)
}

pub fn nearby(c: &Catalog, [x, y]: Point) -> Matches {
    let mut ranked = Vec::new();
    if !valid([x, y]) {
        return vec![];
    }
    for r in c.regions.iter().filter(|r| r.package.is_some()) {
        let [w, s, e, n] = r.bounds;
        let dx = [x, x - 360., x + 360.]
            .into_iter()
            .map(|v| (v - v.clamp(w, e)).abs())
            .fold(360., f64::min);
        let km = 111.2 * (dx * y.to_radians().cos()).hypot(y - y.clamp(s, n));
        if km <= 100. {
            ranked.push((km, r));
        }
    }
    ranked.sort_by(|a, b| a.0.total_cmp(&b.0));
    ranked
        .into_iter()
        .map(|(km, r)| {
            (
                r.id.clone(),
                if km == 0. {
                    "Inside".into()
                } else {
                    format!("{km:.1} km")
                },
            )
        })
        .collect()
}

// Clip a segment to both coordinate intervals, including shared edges.
fn crosses([x, y]: Point, [mut u, v]: Point, [w, s, e, n]: [f64; 4]) -> bool {
    if (u - x).abs() > 180. {
        u += if u > x { -360. } else { 360. };
        let shift = if u > x { -360. } else { 360. };
        return crosses([x, y], [u, v], [w, s, e, n])
            || crosses([x + shift, y], [u + shift, v], [w, s, e, n]);
    }
    let (mut lo, mut hi) = (0f64, 1f64);
    for (a, d, l, h) in [(x, u - x, w, e), (y, v - y, s, n)] {
        if d == 0. {
            if a < l || a > h {
                return false;
            }
        } else {
            let (p, q) = ((l - a) / d, (h - a) / d);
            lo = lo.max(p.min(q));
            hi = hi.min(p.max(q));
        }
    }
    lo <= hi
}

pub fn route(c: &Catalog, xml: &str) -> Result<Matches> {
    if xml.len() > 4 * 1024 * 1024 {
        return Err("GPX exceeds 4 MiB".into());
    }
    let doc = roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            nodes_limit: 300_000,
            ..Default::default()
        },
    )
    .map_err(|_| "Invalid GPX file")?;
    if !doc.root_element().has_tag_name("gpx") {
        return Err("Expected GPX".into());
    }
    let mut lines = Vec::new();
    for group in doc
        .descendants()
        .filter(|n| n.has_tag_name("trkseg") || n.has_tag_name("rte"))
    {
        let mut last = None;
        let tag = if group.has_tag_name("rte") {
            "rtept"
        } else {
            "trkpt"
        };
        for node in group.children().filter(|n| n.has_tag_name(tag)) {
            let attr = |name: &str| {
                node.attribute(name)
                    .and_then(|v| v.parse().ok())
                    .ok_or("Invalid GPX point")
            };
            let point = [attr("lon")?, attr("lat")?];
            if !valid(point) {
                return Err("Invalid GPX coordinates".into());
            }
            lines.push((last.unwrap_or(point), point));
            last = Some(point);
        }
    }
    if lines.is_empty() {
        return Err("No track or route in GPX".into());
    }
    if lines.len() * c.regions.len() > 20_000_000 {
        return Err("Simplify this track before checking maps".into());
    }
    Ok(c.regions
        .iter()
        .filter(|r| r.package.is_some() && lines.iter().any(|&(a, b)| crosses(a, b, r.bounds)))
        .map(|r| (r.id.clone(), String::new()))
        .collect())
}

#[cfg(all(test, feature = "simulation"))]
mod tests {
    use super::*;
    #[test]
    fn edges_overlap_and_distance() {
        let mut c = crate::simulation::catalog().unwrap();
        assert_eq!(nearby(&c, [5.125, 52.09]).len(), 2);
        assert!(nearby(&c, [5.125, 52.09]).iter().all(|r| r.1 == "Inside"));
        assert!(nearby(&c, [5.15, 52.09])[0].0.ends_with("east"));
        assert!(nearby(&c, [0., 0.]).is_empty());
        for r in &mut c.regions {
            r.bounds = [5., 52., 6., 53.]
        }
        assert_eq!(nearby(&c, [5.5, 52.5]).len(), 2);
    }
    #[test]
    fn sparse_and_disconnected() {
        let c = crate::simulation::catalog().unwrap();
        let xml = include_str!("../tests/fixtures/sparse.gpx");
        assert_eq!(route(&c, xml).unwrap().len(), 2);
        assert!(
            route(&c, &xml.replace("/>\n", "/></trkseg><trkseg>"))
                .unwrap()
                .is_empty()
        );
        assert!(route(&c, "<gpx/>").is_err());
        assert!(!crosses([179., 0.], [-179., 0.], [-1., -1., 1., 1.]));
    }
}
