// The log of the NDK, for tests on the build machine.
#pragma once

#include <cstdarg>
#include <cstdio>

enum { ANDROID_LOG_INFO = 4, ANDROID_LOG_WARN = 5 };

__attribute__((format(printf, 3, 4))) inline int __android_log_print(int, const char* tag, const char* format, ...) {
    va_list values;
    va_start(values, format);
    fprintf(stderr, "%s: ", tag);
    vfprintf(stderr, format, values);
    fputc('\n', stderr);
    va_end(values);
    return 0;
}
