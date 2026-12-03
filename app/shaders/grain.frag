// Gecko built-in effect: moving film grain, drawn over anything.
#version 460 core
#include <flutter/runtime_effect.glsl>

precision mediump float;

uniform vec2 uSize;
uniform float uTime;
uniform float uAmount;

out vec4 fragColor;

float hash(vec2 p) {
    return fract(sin(dot(p, vec2(12.9898, 78.233))) * 43758.5453);
}

void main() {
    vec2 p = floor(FlutterFragCoord().xy / 1.5);
    float g = hash(p + floor(uTime * 24.0) * 17.0);
    float a = abs(g - 0.5) * 2.0 * uAmount;
    fragColor = vec4(vec3(step(0.5, g)) * a, a);
}
