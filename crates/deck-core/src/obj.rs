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
            match head {
                "v" => {
                    let x = parse_f32(parts.next(), line_no, "v.x")?;
                    let y = parse_f32(parts.next(), line_no, "v.y")?;
                    let z = parse_f32(parts.next(), line_no, "v.z")?;
                    positions.push([x, y, z]);
                }
                "vn" => {
                    let x = parse_f32(parts.next(), line_no, "vn.x")?;
                    let y = parse_f32(parts.next(), line_no, "vn.y")?;
                    let z = parse_f32(parts.next(), line_no, "vn.z")?;
                    normals.push(normalize([x, y, z]));
                }
                "f" => {
                    let face_tokens: Vec<&str> = parts.collect();
                    if face_tokens.len() < 3 {
                        continue;
                    }
                    let mut face_indices = Vec::with_capacity(face_tokens.len());
                    for tok in face_tokens {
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
                        face_indices.push(idx);
                    }
                    // Fan triangulation for triangles, quads, and convex polygons.
                    for i in 1..(face_indices.len() - 1) {
                        let (a, b, c) = (face_indices[0], face_indices[i], face_indices[i + 1]);
                        indices.push(a);
                        indices.push(b);
                        indices.push(c);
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
                let p0 = raw_vertices[i0].pos;
                let p1 = raw_vertices[i1].pos;
                let p2 = raw_vertices[i2].pos;
                let fnrm = normalize(cross(sub(p1, p0), sub(p2, p0)));
                for idx in [i0, i1, i2] {
                    let n = raw_vertices[idx].normal;
                    if dot(n, n) < 1e-6 {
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
        let center = [
            (min_p[0] + max_p[0]) * 0.5,
            (min_p[1] + max_p[1]) * 0.5,
            (min_p[2] + max_p[2]) * 0.5,
        ];
        let mut radius = 0.0f32;
        for v in &mut raw_vertices {
            v.pos = sub(v.pos, center);
            radius = radius.max(dot(v.pos, v.pos).sqrt());
        }
        if radius > 1e-6 {
            let inv = 1.0 / radius;
            for v in &mut raw_vertices {
                v.pos = [v.pos[0] * inv, v.pos[1] * inv, v.pos[2] * inv];
            }
        }

        Ok(Mesh {
            vertices: raw_vertices,
            indices,
        })
    }
}

fn parse_f32(tok: Option<&str>, line_no: usize, label: &str) -> Result<f32, String> {
    tok.ok_or_else(|| format!("line {}: missing {label}", line_no + 1))?
        .parse::<f32>()
        .map_err(|_| format!("line {}: invalid float for {label}", line_no + 1))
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

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn normalize(v: [f32; 3]) -> [f32; 3] {
    let len = dot(v, v).sqrt();
    if len > 1e-6 {
        [v[0] / len, v[1] / len, v[2] / len]
    } else {
        [0.0, 1.0, 0.0]
    }
}
