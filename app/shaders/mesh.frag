// Gecko built-in effect: a living mesh gradient. Four colour fields drift
// and warp into each other; the bass swells them. Film grain on top keeps
// the gradients from banding.
#version 460 core
#include <flutter/runtime_effect.glsl>

precision mediump float;

uniform vec2 uSize;
uniform float uTime;
uniform float uEnergy;
uniform float uIntensity;
uniform float uGrain;
uniform vec4 uBase;
uniform vec4 uC0;
uniform vec4 uC1;
uniform vec4 uC2;
uniform vec4 uC3;

out vec4 fragColor;

float hash(vec2 p) {
    return fract(sin(dot(p, vec2(12.9898, 78.233))) * 43758.5453);
}

float field(vec2 uv, vec2 c, float r) {
    vec2 d = uv - c;
    return exp(-dot(d, d) / (r * r));
}

void main() {
    vec2 p = FlutterFragCoord().xy;
    vec2 uv = p / uSize;
    float aspect = uSize.x / max(uSize.y, 1.0);
    vec2 q = vec2(uv.x * aspect, uv.y);
    float t = uTime * 0.11;

    // Domain warp: the space itself flows, so the fields fold into each other.
    vec2 w = q;
    w += 0.10 * vec2(sin(q.y * 3.1 + t * 1.7), cos(q.x * 2.7 - t * 1.3));
    w += 0.05 * vec2(sin(q.y * 7.3 - t * 2.2), cos(q.x * 6.1 + t * 1.9));

    float r = 0.42 + 0.10 * uEnergy;
    vec2 c0 = vec2(aspect * (0.20 + 0.15 * sin(t * 0.9)), 0.18 + 0.10 * cos(t * 1.1));
    vec2 c1 = vec2(aspect * (0.85 + 0.12 * cos(t * 0.7)), 0.30 + 0.14 * sin(t * 0.8 + 1.0));
    vec2 c2 = vec2(aspect * (0.30 + 0.20 * cos(t * 0.6 + 2.0)), 0.75 + 0.10 * sin(t * 1.2));
    vec2 c3 = vec2(aspect * (0.75 + 0.15 * sin(t * 1.0 + 3.0)), 0.95 + 0.08 * cos(t * 0.9));

    float f0 = field(w, c0, r);
    float f1 = field(w, c1, r * 0.9);
    float f2 = field(w, c2, r * 1.1);
    float f3 = field(w, c3, r);

    vec3 col = uBase.rgb;
    col = mix(col, uC0.rgb, f0 * uC0.a * uIntensity);
    col = mix(col, uC1.rgb, f1 * uC1.a * uIntensity);
    col = mix(col, uC2.rgb, f2 * uC2.a * uIntensity);
    col = mix(col, uC3.rgb, f3 * uC3.a * uIntensity);

    float g = hash(p + fract(uTime) * 91.0) - 0.5;
    col += g * uGrain;
    fragColor = vec4(col, 1.0);
}
