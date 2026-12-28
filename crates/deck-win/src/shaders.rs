//! Built-in HLSL shaders for SmoothDeck's fullscreen background engine.
//! All pixel shaders receive the shared `FrameCB` constant buffer at register(b0):
//!   float iTime; float iPage; float2 iResolution; float2 iMouse; float2 iPad;
//! Note: Built-in presets intentionally keep the background stationary across page flips (`iPage` ignored).

pub const FULLSCREEN_VS: &str = r#"
struct VSOut {
    float4 pos : SV_POSITION;
    float2 uv  : TEXCOORD0;
};

VSOut main(uint id : SV_VertexID) {
    VSOut o;
    float2 uv = float2((id << 1) & 2, id & 2);
    o.uv = uv;
    o.pos = float4(uv * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
    return o;
}
"#;

pub const AURORA_PS: &str = r#"
cbuffer FrameCB : register(b0) {
    float iTime;
    float iPage;
    float2 iResolution;
    float2 iMouse;
    float2 iPad;
};

float hash21(float2 p) {
    p = frac(p * float2(123.34, 456.21));
    p += dot(p, p + 45.32);
    return frac(p.x * p.y);
}

float noise(float2 p) {
    float2 i = floor(p);
    float2 f = frac(p);
    float2 u = f * f * (3.0 - 2.0 * f);
    return lerp(
        lerp(hash21(i), hash21(i + float2(1.0, 0.0)), u.x),
        lerp(hash21(i + float2(0.0, 1.0)), hash21(i + float2(1.0, 1.0)), u.x),
        u.y
    );
}

float fbm(float2 p) {
    float v = 0.0;
    float a = 0.5;
    float2x2 m = float2x2(0.80, -0.60, 0.60, 0.80);
    for (int i = 0; i < 4; i++) {
        v += a * noise(p);
        p = mul(m, p) * 2.04 + float2(1.7, 9.2);
        a *= 0.5;
    }
    return v;
}

float4 main(float4 pos : SV_POSITION, float2 uv : TEXCOORD0) : SV_Target {
    float aspect = iResolution.x / max(iResolution.y, 1.0);
    float2 p = (uv - 0.5) * float2(aspect, 1.0);
    float2 par = (iMouse - 0.5) * 0.14;
    p += par * 0.35;

    float t = iTime * 0.22;
    float3 col = lerp(float3(0.025, 0.032, 0.085), float3(0.06, 0.035, 0.14), smoothstep(0.55, -0.5, p.y));
    col += float3(0.02, 0.08, 0.12) * smoothstep(-0.2, 0.6, p.y) * 0.5;

    float3 c1 = float3(0.10, 0.96, 0.72);
    float3 c2 = float3(0.28, 0.56, 1.00);
    float3 c3 = float3(0.76, 0.28, 0.98);

    float w1 = sin(p.x * 1.9 + t * 1.3 + fbm(float2(p.x * 1.1 + t, t * 0.6)) * 2.4) * 0.16;
    float d1 = abs(p.y + 0.04 + w1);
    float band1 = exp(-d1 * 8.5) * (0.55 + 0.45 * fbm(float2(p.x * 3.2 - t, p.y * 5.0 + t)));

    float w2 = cos(p.x * 1.5 - t * 0.9 + fbm(float2(p.x * 1.3 - t * 0.7, 3.1 + t)) * 2.1) * 0.18;
    float d2 = abs(p.y - 0.12 + w2);
    float band2 = exp(-d2 * 7.2) * (0.50 + 0.50 * fbm(float2(p.x * 2.7 + t * 0.8, p.y * 4.5 - t)));

    float w3 = sin(p.x * 2.3 + t * 0.7 + 1.4) * 0.12;
    float d3 = abs(p.y + 0.20 + w3);
    float band3 = exp(-d3 * 9.0) * (0.45 + 0.55 * noise(float2(p.x * 5.0 + t * 1.5, p.y * 2.0)));

    float ray1 = smoothstep(0.0, 0.35, -p.y - w1 + 0.32) * exp(-max(0.0, -p.y - w1 - 0.02) * 3.2);
    col += c1 * (band1 * 0.95 + ray1 * 0.18);
    col += c2 * (band2 * 0.85);
    col += c3 * (band3 * 0.62);

    float2 sg = floor((uv + par * 0.08) * float2(120.0, 68.0));
    float sr = hash21(sg);
    if (sr > 0.986) {
        float2 sf = frac((uv + par * 0.08) * float2(120.0, 68.0)) - 0.5;
        float twinkle = 0.55 + 0.45 * sin(iTime * (1.8 + sr * 4.0) + sr * 50.0);
        float star = smoothstep(0.28, 0.02, length(sf)) * twinkle;
        col += float3(0.85, 0.92, 1.0) * star * 0.65;
    }

    float cg = exp(-length(uv - iMouse) * 3.6) * 0.10;
    col += float3(0.35, 0.78, 1.0) * cg;

    float vig = 1.0 - smoothstep(0.45, 1.25, length((uv - 0.5) * float2(1.35, 1.2)));
    col *= 0.82 + 0.25 * vig;
    return float4(saturate(col), 1.0);
}
"#;

pub const NEBULA_PS: &str = r#"
cbuffer FrameCB : register(b0) {
    float iTime;
    float iPage;
    float2 iResolution;
    float2 iMouse;
    float2 iPad;
};

float hash21(float2 p) {
    p = frac(p * float2(234.34, 435.345));
    p += dot(p, p + 34.23);
    return frac(p.x * p.y);
}

float noise(float2 p) {
    float2 i = floor(p);
    float2 f = frac(p);
    float2 u = f * f * (3.0 - 2.0 * f);
    return lerp(
        lerp(hash21(i), hash21(i + float2(1.0, 0.0)), u.x),
        lerp(hash21(i + float2(0.0, 1.0)), hash21(i + float2(1.0, 1.0)), u.x),
        u.y
    );
}

// 4-octave FBM: visually silky while cutting per-pixel shader cost significantly.
float fbm(float2 p) {
    float v = 0.0;
    float a = 0.52;
    float2x2 rot = float2x2(0.82, 0.57, -0.57, 0.82);
    for (int i = 0; i < 4; i++) {
        v += a * noise(p);
        p = mul(rot, p) * 2.02;
        a *= 0.5;
    }
    return v;
}

float4 main(float4 pos : SV_POSITION, float2 uv : TEXCOORD0) : SV_Target {
    float aspect = iResolution.x / max(iResolution.y, 1.0);
    float2 p = (uv - 0.5) * float2(aspect, 1.0) * 1.9;
    float2 par = (iMouse - 0.5) * 0.45;
    p += par * 0.3;

    float t = iTime * 0.14;
    float2 q = float2(
        fbm(p + float2(t, 0.0)),
        fbm(p + float2(5.2, 1.3 - t * 0.8))
    );
    float2 r = float2(
        fbm(p + 2.8 * q + float2(1.7 + t * 0.4, 9.2)),
        fbm(p + 2.8 * q + float2(8.3, 2.8 + t * 0.3))
    );
    float f = fbm(p + 2.2 * r);

    float3 col = float3(0.05, 0.04, 0.12);
    col = lerp(col, float3(0.14, 0.38, 0.92), saturate(length(q) * 0.9));
    col = lerp(col, float3(0.76, 0.24, 0.82), saturate(r.x * 1.1 - 0.15));
    col = lerp(col, float3(1.00, 0.48, 0.42), saturate(f * f * 1.4 - 0.25));
    col = lerp(col, float3(0.24, 0.92, 0.88), smoothstep(0.55, 0.92, r.y) * 0.55);

    float ridge = smoothstep(0.45, 0.55, abs(frac(f * 3.0) - 0.5));
    col += float3(0.95, 0.85, 1.0) * (1.0 - ridge) * 0.06;

    float vig = 1.0 - smoothstep(0.35, 1.3, length((uv - 0.5) * float2(1.3, 1.15)));
    col *= 0.72 + 0.32 * vig;
    return float4(saturate(col), 1.0);
}
"#;

pub const CYBER_GRID_PS: &str = r#"
cbuffer FrameCB : register(b0) {
    float iTime;
    float iPage;
    float2 iResolution;
    float2 iMouse;
    float2 iPad;
};

float4 main(float4 pos : SV_POSITION, float2 uv : TEXCOORD0) : SV_Target {
    float aspect = iResolution.x / max(iResolution.y, 1.0);
    float2 p = float2((uv.x - 0.5) * aspect, 0.5 - uv.y);
    float2 tilt = (iMouse - 0.5) * 0.12;
    p.x -= tilt.x * 0.5;
    p.y -= tilt.y * 0.35;

    float horizon = 0.04;
    float3 sky = lerp(float3(0.22, 0.04, 0.34), float3(0.02, 0.02, 0.09), saturate((p.y - horizon) * 2.2));
    float3 col = sky;

    float2 sunPos = float2(0.0, horizon + 0.18);
    float sd = length(p - sunPos);
    float sunDisc = smoothstep(0.205, 0.195, sd);
    float stripes = step(0.18, frac((p.y - horizon) * 24.0)) + step(0.19, p.y - horizon);
    float3 sunCol = lerp(float3(1.0, 0.22, 0.58), float3(1.0, 0.88, 0.28), saturate((p.y - horizon) * 3.0));
    col += sunCol * sunDisc * saturate(stripes);
    col += float3(1.0, 0.26, 0.62) * exp(-sd * 4.2) * 0.52;

    col += float3(0.28, 0.92, 1.0) * exp(-abs(p.y - horizon) * 36.0) * 0.85;

    if (p.y < horizon) {
        float depth = max(horizon - p.y, 0.002);
        float z = 0.38 / depth + iTime * 0.9;
        float x = p.x / depth * 0.38;
        float2 g = abs(frac(float2(x, z) - 0.5) - 0.5) / max(fwidth(float2(x, z)), 0.002);
        float lineMask = 1.0 - saturate(min(g.x, g.y));
        float distFade = exp(-depth * 0.6) * saturate(depth * 14.0);
        float3 floorCol = lerp(float3(0.03, 0.015, 0.08), float3(0.10, 0.02, 0.16), saturate(1.0 - depth * 2.0));
        float3 neon = lerp(float3(0.18, 0.92, 1.0), float3(1.0, 0.22, 0.78), smoothstep(0.0, 0.45, depth));
        col = floorCol + neon * lineMask * distFade * 1.15;
    }

    col *= 0.96 + 0.04 * sin(uv.y * iResolution.y * 1.5);
    return float4(saturate(col), 1.0);
}
"#;

pub const CRYSTAL_WARP_PS: &str = r#"
cbuffer FrameCB : register(b0) {
    float iTime;
    float iPage;
    float2 iResolution;
    float2 iMouse;
    float2 iPad;
};

float2x2 rot(float a) {
    float s = sin(a), c = cos(a);
    return float2x2(c, -s, s, c);
}

float sdOctahedron(float3 p, float s) {
    p = abs(p);
    return (p.x + p.y + p.z - s) * 0.57735027;
}

float sdTorus(float3 p, float2 t) {
    float2 q = float2(length(p.xz) - t.x, p.y);
    return length(q) - t.y;
}

float map(float3 p, out float mat) {
    float3 q = p;
    q.xz = mul(rot(iTime * 0.45), q.xz);
    q.yz = mul(rot(iTime * 0.28 + (iMouse.y - 0.5) * 1.1), q.yz);
    q.xy = mul(rot((iMouse.x - 0.5) * 1.2), q.xy);
    float dCrystal = sdOctahedron(q, 1.15);

    float3 r1 = p;
    r1.yz = mul(rot(0.9 + sin(iTime * 0.3) * 0.2), r1.yz);
    r1.xz = mul(rot(iTime * 0.55), r1.xz);
    float dRing1 = sdTorus(r1, float2(1.85, 0.045));

    float3 r2 = p;
    r2.xy = mul(rot(-0.7 + cos(iTime * 0.25) * 0.2), r2.xy);
    r2.xz = mul(rot(-iTime * 0.38), r2.xz);
    float dRing2 = sdTorus(r2, float2(2.35, 0.032));

    float d = dCrystal;
    mat = 0.0;
    if (dRing1 < d) { d = dRing1; mat = 1.0; }
    if (dRing2 < d) { d = dRing2; mat = 2.0; }
    return d;
}

float3 calcNormal(float3 p) {
    float2 e = float2(0.0025, 0.0);
    float m;
    return normalize(float3(
        map(p + e.xyy, m) - map(p - e.xyy, m),
        map(p + e.yxy, m) - map(p - e.yxy, m),
        map(p + e.yyx, m) - map(p - e.yyx, m)
    ));
}

float4 main(float4 pos : SV_POSITION, float2 uv : TEXCOORD0) : SV_Target {
    float aspect = iResolution.x / max(iResolution.y, 1.0);
    float2 p = float2((uv.x - 0.5) * aspect, 0.5 - uv.y) * 2.0;

    float3 ro = float3(0.0, 0.0, 4.7);
    float3 rd = normalize(float3(p, -1.75));

    float3 bg = lerp(float3(0.02, 0.03, 0.09), float3(0.09, 0.03, 0.16), saturate(0.5 + p.y * 0.45));
    bg += float3(0.18, 0.42, 0.95) * exp(-length(p) * 1.9) * 0.32;
    float3 col = bg;

    // Analytic bounding-sphere early exit skips raymarch loop for outer background pixels.
    float b = dot(ro, rd);
    float c = dot(ro, ro) - 2.65 * 2.65;
    float disc = b * b - c;
    if (disc >= 0.0) {
        float t = max(0.0, -b - sqrt(disc));
        float tEnd = -b + sqrt(disc);
        float glow = 0.0;
        float mat = 0.0;
        bool hit = false;
        for (int i = 0; i < 42; i++) {
            float3 cur = ro + rd * t;
            float d = map(cur, mat);
            glow += 0.015 / (0.045 + abs(d));
            if (d < 0.003) {
                hit = true;
                break;
            }
            t += d;
            if (t > tEnd) break;
        }

        if (hit) {
            float3 hp = ro + rd * t;
            float3 n = calcNormal(hp);
            float3 l1 = normalize(float3(0.8, 0.9, 0.7));
            float3 l2 = normalize(float3(-0.9, -0.3, 0.5));
            float diff1 = saturate(dot(n, l1));
            float diff2 = saturate(dot(n, l2));
            float fres = pow(1.0 - saturate(dot(n, -rd)), 3.2);
            float3 spec = pow(saturate(dot(reflect(-l1, n), -rd)), 36.0) * float3(1.0, 0.95, 1.0);

            if (mat < 0.5) {
                float3 irid = 0.5 + 0.5 * cos(float3(0.0, 2.0, 4.0) + fres * 4.5 + iTime * 0.6 + hp.y);
                col = bg * 0.35 + float3(0.12, 0.25, 0.58) * diff1 + float3(0.68, 0.22, 0.92) * diff2 + irid * fres * 1.15 + spec;
            } else if (mat < 1.5) {
                col = float3(0.24, 0.92, 1.0) * (0.45 + 0.65 * fres) + spec * 0.5;
            } else {
                col = float3(0.95, 0.32, 0.85) * (0.45 + 0.65 * fres) + spec * 0.5;
            }
        }
        col += float3(0.25, 0.68, 1.0) * min(glow * 0.08, 0.45);
    }

    return float4(saturate(col), 1.0);
}
"#;

pub const MODEL3D_VS: &str = r#"
cbuffer ModelCB : register(b0) {
    float4x4 uMvp;
    float4x4 uModel;
    float4 uEyeTime;
};

struct VSIn {
    float3 pos : POSITION;
    float3 nrm : NORMAL;
};

struct VSOut {
    float4 pos      : SV_POSITION;
    float3 worldPos : TEXCOORD0;
    float3 worldNrm : TEXCOORD1;
};

VSOut main(VSIn i) {
    VSOut o;
    float4 wp = mul(float4(i.pos, 1.0), uModel);
    o.worldPos = wp.xyz;
    o.worldNrm = normalize(mul(float4(i.nrm, 0.0), uModel).xyz);
    o.pos = mul(float4(i.pos, 1.0), uMvp);
    return o;
}
"#;

pub const MODEL3D_PS: &str = r#"
cbuffer ModelCB : register(b0) {
    float4x4 uMvp;
    float4x4 uModel;
    float4 uEyeTime;
};

struct PSIn {
    float4 pos      : SV_POSITION;
    float3 worldPos : TEXCOORD0;
    float3 worldNrm : TEXCOORD1;
};

float4 main(PSIn i) : SV_Target {
    float3 n = normalize(i.worldNrm);
    float3 v = normalize(uEyeTime.xyz - i.worldPos);

    float3 lKey = normalize(float3(2.2, 2.8, 2.4));
    float3 lFill = normalize(float3(-2.6, 0.6, 1.2));
    float3 lRim = normalize(float3(0.0, 1.4, -2.8));

    float diffKey = saturate(dot(n, lKey));
    float diffFill = saturate(dot(n, lFill));
    float diffRim = saturate(dot(n, lRim));

    float3 hKey = normalize(lKey + v);
    float specKey = pow(saturate(dot(n, hKey)), 48.0);
    float fres = pow(1.0 - saturate(dot(n, v)), 3.0);

    float3 baseCol = float3(0.22, 0.28, 0.42);
    float3 irid = 0.5 + 0.5 * cos(float3(0.0, 2.1, 4.2) + uEyeTime.w * 0.4 + fres * 3.0);

    float3 col = baseCol * 0.28
        + float3(0.76, 0.88, 1.0) * diffKey * 0.72
        + float3(0.32, 0.56, 0.98) * diffFill * 0.42
        + float3(0.86, 0.36, 0.98) * diffRim * 0.48
        + irid * fres * 0.65
        + float3(1.0, 0.98, 1.0) * specKey * 0.85;

    return float4(saturate(col), 1.0);
}
"#;

pub const MODEL3D_BACKDROP_PS: &str = r#"
cbuffer FrameCB : register(b0) {
    float iTime;
    float iPage;
    float2 iResolution;
    float2 iMouse;
    float2 iPad;
};

float4 main(float4 pos : SV_POSITION, float2 uv : TEXCOORD0) : SV_Target {
    float aspect = iResolution.x / max(iResolution.y, 1.0);
    float2 p = (uv - 0.5) * float2(aspect, 1.0);
    float d = length(p - (iMouse - 0.5) * 0.15);
    float3 c = lerp(float3(0.11, 0.10, 0.24), float3(0.02, 0.025, 0.06), saturate(d * 1.1));
    c += float3(0.18, 0.35, 0.72) * exp(-d * 2.8) * 0.25;
    c += float3(0.55, 0.20, 0.72) * exp(-length(p + float2(0.4, -0.25)) * 2.4) * 0.15;
    return float4(saturate(c), 1.0);
}
"#;
