#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>

#include "../wrapper.h"

static void trampoline(int level, const char *fmt, va_list args, void *data)
{
    const RassteriseLogSink *sink = data;
    char buffer[1024];
    va_list copy;

    va_copy(copy, args);
    int length = vsnprintf(buffer, sizeof buffer, fmt, copy);
    va_end(copy);
    if (length < 0)
        return;
    if ((size_t)length < sizeof buffer) {
        sink->callback(level, buffer, sink->data);
        return;
    }

    char *heap = malloc((size_t)length + 1);
    if (heap == NULL)
        return;
    vsnprintf(heap, (size_t)length + 1, fmt, args);
    sink->callback(level, heap, sink->data);
    free(heap);
}

void rassterise_set_log_sink(ASS_Library *library, const RassteriseLogSink *sink)
{
    ass_set_message_cb(library, trampoline, (void *)sink);
}
