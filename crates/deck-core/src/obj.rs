//! Pure-Rust Wavefront `.obj` parser with fan triangulation, automatic normal computation,
//! and bounding-sphere normalization for the Direct3D 11 3D background renderer.

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vertex3D {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
}

#[derive(Clone, Debug, PartialEq)]
pub struct Mesh {
    pub vertices: Vec<Vertex3D>,
    pub indices: Vec<u32>,
}

impl Mesh {
    pub fn parse(source: &str) -> Result<Self, String> {
        // Limit each stream independently. A small file can repeat the
        // same position millions of times in a single face.
        Self::parse_bounded(source, 1 << 20)
    }

    fn parse_bounded(source: &str, max: usize) -> Result<Self, String> {
        let mut positions: Vec<[f32; 3]> = Vec::new();
        let mut normals: Vec<[f32; 3]> = Vec::new();
        let mut raw_vertices: Vec<Vertex3D> = Vec::new();
        let mut indices: Vec<u32> = Vec::new();
        let mut missing_any_normal = false;

        for (line_no, line) in source.lines().enumerate() {
            let line = line.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let mut parts = line.split_whitespace();
            let Some(head) = parts.next() else {
                continue;
            };
            let check = |count: usize, label: &str| {
                if count >= max {
                    Err(format!("line {}: OBJ exceeds {max} {label}", line_no + 1))
                } else {
                    Ok(())
                }
            };
            match head {
                "v" => {
                    let x = parse_f32(parts.next(), line_no, "v.x")?;
                    let y = parse_f32(parts.next(), line_no, "v.y")?;
                    let z = parse_f32(parts.next(), line_no, "v.z")?;
                    check(positions.len(), "positions")?;
                    positions.push([x, y, z]);
                }
                "vn" => {
                    let x = parse_f32(parts.next(), line_no, "vn.x")?;
                    let y = parse_f32(parts.next(), line_no, "vn.y")?;
                    let z = parse_f32(parts.next(), line_no, "vn.z")?;
                    check(normals.len(), "normals")?;
                    normals.push(normalize([x, y, z].map(f64::from)));
                }
                "f" => {
                    if parts.clone().nth(2).is_none() {
                        continue;
                    }
                    let first = raw_vertices.len() as u32;
                    for tok in parts {
                        check(raw_vertices.len(), "expanded vertices")?;
                        let (vi, ni) =
                            parse_face_token(tok, positions.len(), normals.len(), line_no)?;
                        let pos = positions[vi];
                        let normal = match ni {
                            Some(n) => normals[n],
                            None => {
                                missing_any_normal = true;
                                [0.0, 0.0, 0.0]
                            }
                        };
                        let idx = raw_vertices.len() as u32;
                        raw_vertices.push(Vertex3D { pos, normal });
                        // Each vertex after the first two closes a triangle.
                        if idx >= first + 2 {
                            indices.extend([first, idx - 1, idx]);
                        }
                    }
                }
                _ => {}
            }
        }

        if raw_vertices.is_empty() || indices.is_empty() {
            return Err("OBJ contains no valid geometry faces".to_string());
        }

        // Compute flat face normals for any vertices lacking explicit normals.
        if missing_any_normal {
            for tri in indices.as_chunks::<3>().0 {
                let (i0, i1, i2) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
                let p0 = raw_vertices[i0].pos.map(f64::from);
                let p1 = raw_vertices[i1].pos.map(f64::from);
                let p2 = raw_vertices[i2].pos.map(f64::from);
                let fnrm = normalize(cross(sub(p1, p0), sub(p2, p0)));
                for idx in [i0, i1, i2] {
                    let n = raw_vertices[idx].normal;
                    if n == [0.; 3] {
                        raw_vertices[idx].normal = fnrm;
                    }
                }
            }
        }

        // Center at origin and normalize bounding-sphere radius to 1.0.
        let mut min_p = [f32::MAX; 3];
        let mut max_p = [f32::MIN; 3];
        for v in &raw_vertices {
            for k in 0..3 {
                min_p[k] = min_p[k].min(v.pos[k]);
                max_p[k] = max_p[k].max(v.pos[k]);
            }
        }
        // Even two valid f32 coordinates can overflow on subtraction.
        // Keep intermediate distances in f64 and narrow only the unit result.
        let center = std::array::from_fn(|k| (f64::from(min_p[k]) + f64::from(max_p[k])) * 0.5);
        let centered = |v: &Vertex3D| sub(v.pos.map(f64::from), center);
        let radius = raw_vertices
            .iter()
            .map(|v| {
                let diff = centered(v);
                dot(diff, diff)
            })
            .fold(0.0, f64::max)
            .sqrt();
        let inverse = if radius > 0. { 1. / radius } else { 0. };
        for v in &mut raw_vertices {
            v.pos = centered(v).map(|x| (x * inverse) as f32);
        }

        Ok(Mesh {
            vertices: raw_vertices,
            indices,
        })
    }
}

fn parse_f32(tok: Option<&str>, line_no: usize, label: &str) -> Result<f32, String> {
    let value = tok
        .ok_or_else(|| format!("line {}: missing {label}", line_no + 1))?
        .parse::<f32>()
        .map_err(|_| format!("line {}: invalid float for {label}", line_no + 1))?;
    if !value.is_finite() {
        return Err(format!("line {}: non-finite {label}", line_no + 1));
    }
    Ok(value)
}

fn parse_face_token(
    tok: &str,
    pos_len: usize,
    nrm_len: usize,
    line_no: usize,
) -> Result<(usize, Option<usize>), String> {
    let mut segs = tok.split('/');
    let v_raw = segs
        .next()
        .ok_or_else(|| format!("line {}: empty face vertex", line_no + 1))?;
    let vi = resolve_index(v_raw, pos_len, line_no)?;
    let _vt = segs.next();
    let ni = match segs.next() {
        Some(s) if !s.is_empty() => Some(resolve_index(s, nrm_len, line_no)?),
        _ => None,
    };
    Ok((vi, ni))
}

fn resolve_index(raw: &str, len: usize, line_no: usize) -> Result<usize, String> {
    let n: isize = raw
        .parse()
        .map_err(|_| format!("line {}: invalid face index '{raw}'", line_no + 1))?;
    let idx = if n > 0 {
        n - 1
    } else if n < 0 {
        len as isize + n
    } else {
        return Err(format!("line {}: face index cannot be 0", line_no + 1));
    };
    if idx < 0 || idx as usize >= len {
        return Err(format!(
            "line {}: face index {n} out of range (len={len})",
            line_no + 1
        ));
    }
    Ok(idx as usize)
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn normalize(v: [f64; 3]) -> [f32; 3] {
    let len = dot(v, v).sqrt();
    if len > 0. {
        v.map(|x| (x / len) as f32)
    } else {
        [0.0, 1.0, 0.0]
    }
}

#[cfg(test)]
mod tests {
    use super::Mesh;

    #[test]
    fn limits_apply_to_each_stream_across_all_faces() {
        let base = "v 0 0 0\nv 1 0 0\nv 0 1 0\n";
        let at_limit = format!("{base}vn 1 0 0\nvn 0 1 0\nvn 0 0 1\nf 1 2 3");
        assert!(Mesh::parse_bounded(&at_limit, 3).is_ok());
        for (extra, field) in [
            ("\nv 1 1 1", "positions"),
            ("\nvn 1 1 1", "normals"),
            (" 1", "expanded vertices"),
            ("\nf 1 2 3", "expanded vertices"),
        ] {
            let err = Mesh::parse_bounded(&format!("{at_limit}{extra}"), 3).unwrap_err();
            assert!(err.contains(field), "{err}");
        }
    }
}
