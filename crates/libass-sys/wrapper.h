#include <ass/ass.h>

/*
 * libass reports messages as a printf format string plus a va_list, which
 * stable Rust cannot consume. log_shim.c formats them and forwards the
 * finished string to a sink instead.
 */
typedef struct Ass2pgsLogSink {
    void (*callback)(int level, const char *message, void *data);
    void *data;
} Ass2pgsLogSink;

/*
 * Route the library's messages to `sink`, which must stay valid until the
 * library is freed or another sink is set.
 */
void ass2pgs_set_log_sink(ASS_Library *library, const Ass2pgsLogSink *sink);
