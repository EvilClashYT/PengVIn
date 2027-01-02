#ifndef NAN_LIMITS
#define NAN_LIMITS

// The title's minimum, maximum and clamp: a value that is no number loses against one that is.
// GLSL's own min, max and clamp leave that case open.
spirv_instruction(set = "GLSL.std.450", id = 79) float nmin(float x, float y);
spirv_instruction(set = "GLSL.std.450", id = 79) vec2 nmin(vec2 x, vec2 y);
spirv_instruction(set = "GLSL.std.450", id = 80) float nmax(float x, float y);
spirv_instruction(set = "GLSL.std.450", id = 80) vec2 nmax(vec2 x, vec2 y);
spirv_instruction(set = "GLSL.std.450", id = 80) vec3 nmax(vec3 x, vec3 y);
spirv_instruction(set = "GLSL.std.450", id = 81) float nclamp(float x, float low, float high);
spirv_instruction(set = "GLSL.std.450", id = 81) vec2 nclamp(vec2 x, vec2 low, vec2 high);
spirv_instruction(set = "GLSL.std.450", id = 81) vec3 nclamp(vec3 x, vec3 low, vec3 high);

float nsat(float x) { return nclamp(x, 0.0, 1.0); }
vec2 nsat(vec2 x) { return nclamp(x, vec2(0.0), vec2(1.0)); }
vec3 nsat(vec3 x) { return nclamp(x, vec3(0.0), vec3(1.0)); }

// Conversions with the title's rule: held inside the range of the integer, and 0 for no number.
uint toUint(float x) { return uint(nclamp(x, 0.0, 4294967040.0)); }
int toInt(float x) { return isnan(x) ? 0 : int(nclamp(x, -2147483648.0, 2147483520.0)); }

#endif
