use deck_core::obj::Mesh;

fn triangle(scale: &str) -> String {
    format!("v 0 0 0\nv {scale} 0 0\nv 0 {scale} 0\nf -3 -2 -1\n")
}

fn norm(v: [f32; 3]) -> f32 {
    v.into_iter().map(|n| n * n).sum::<f32>().sqrt()
}

#[test]
fn non_finite_values_are_refused_at_the_source_line() {
    for number in ["NaN", "inf", "-inf", "1e300"] {
        for (line, src) in [
            (2, triangle(number)),
            (1, format!("vn 1 1 {number}\n{}", triangle("1"))),
        ] {
            let message =
                Mesh::parse(&src).expect_err("non-finite OBJ data must never reach the GPU");
            assert!(message.contains(&format!("line {line}:")), "{message}");
        }
    }
}

#[test]
fn triangle_shape_and_face_normal_are_invariant_across_coordinate_scales() {
    for scale in ["1e-35", "1e-10", "1", "1e10", "1e35", "3.4e38"] {
        let mesh = Mesh::parse(&triangle(scale)).unwrap();
        for vertex in &mesh.vertices {
            assert!(
                (norm(vertex.pos) - 1.).abs() < 1e-5,
                "scale={scale}: {vertex:?}"
            );
            assert_eq!(vertex.normal, [0., 0., 1.], "scale={scale}: {vertex:?}");
        }
        assert_eq!(mesh.indices, [0, 1, 2]);
    }
}

#[test]
fn extreme_opposite_ends_and_explicit_normals_do_not_overflow() {
    let source = "v -3e38 0 0\nv 3e38 0 0\nv 0 3e38 0\nvn 1e30 1e30 0\nf 1//1 2//1 3//1";
    let mesh = Mesh::parse(source).unwrap();
    for vertex in &mesh.vertices {
        assert!(vertex.pos.iter().all(|v| v.is_finite()));
        assert!((norm(vertex.normal) - 1.).abs() < 1e-5, "{vertex:?}");
        assert!((vertex.normal[0] - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-5);
    }
}

#[test]
fn degenerate_data_is_finite_and_bad_indices_are_diagnostic() {
    let mesh = Mesh::parse("v 2 2 2\nf 1 1 1").unwrap();
    assert_eq!(mesh.vertices.len(), 3);
    assert!(mesh
        .vertices
        .iter()
        .all(|v| v.pos == [0.; 3] && norm(v.normal) == 1.));
    for index in ["0", "-2", "2", "bad", "1//1"] {
        let error = Mesh::parse(&format!("v 1 1 1\nf 1 {index} 1")).unwrap_err();
        assert!(error.contains("line 2:"), "{error}");
    }
}

#[test]
fn fan_indices_are_local_to_each_face_and_ignore_incomplete_faces() {
    let src = "v 0 0 0\nv 2 0 0\nv 2 2 0\nv 1 3 0\nv 0 2 0\nf 1 2\nf 1 2 3 4 5\nf -5 -4 -3\n";
    let mesh = Mesh::parse(src).unwrap();
    assert_eq!(mesh.indices, [0, 1, 2, 0, 2, 3, 0, 3, 4, 5, 6, 7]);
    assert_eq!(mesh.vertices.len(), 8);
    assert!(mesh.vertices.iter().all(|v| v.normal == [0., 0., 1.]));
}
