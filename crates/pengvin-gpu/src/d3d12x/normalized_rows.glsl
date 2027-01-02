#ifndef NORMALIZED_ROWS
#define NORMALIZED_ROWS

float normalizedRow(float value, float high, float low) {
    precise float first = value * high;
    return fma(value, low, first);
}

float unormByte(uint v) {
    return normalizedRow(float(v), 65793.0 / 16777216.0, (1.0 / 255.0) / 16777216.0);
}

float unormWord(uint v) {
    return normalizedRow(float(v), 1.0 / 65536.0, (1.0 / 65535.0) / 65536.0);
}

#endif
