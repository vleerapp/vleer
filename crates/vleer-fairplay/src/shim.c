
#define _GNU_SOURCE
#include <pthread.h>
#include <setjmp.h>
#include <signal.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static __thread sigjmp_buf *vleer_fp_jump;
static struct sigaction vleer_fp_saved[3];
static pthread_once_t vleer_fp_installed = PTHREAD_ONCE_INIT;
static const int vleer_fp_signals[3] = {SIGABRT, SIGSEGV, SIGBUS};

static void vleer_fp_crashed(int sig)
{
    if (vleer_fp_jump) {
        sigjmp_buf *back = vleer_fp_jump;
        vleer_fp_jump = NULL;
        siglongjmp(*back, 1);
    }
    int slot = sig == SIGABRT ? 0 : sig == SIGSEGV ? 1 : 2;
    sigaction(sig, &vleer_fp_saved[slot], NULL);
    raise(sig);
}

static void vleer_fp_install(void)
{
    struct sigaction ours;
    memset(&ours, 0, sizeof ours);
    ours.sa_handler = vleer_fp_crashed;
    sigemptyset(&ours.sa_mask);
    for (int i = 0; i < 3; i++) {
        sigaction(vleer_fp_signals[i], &ours, &vleer_fp_saved[i]);
    }
}

int vleer_fairplay_guard(void (*body)(void *), void *ctx)
{
    pthread_once(&vleer_fp_installed, vleer_fp_install);
    sigjmp_buf here;
    sigjmp_buf *outer = vleer_fp_jump;
    volatile int crashed = 0;
    if (sigsetjmp(here, 1) == 0) {
        vleer_fp_jump = &here;
        body(ctx);
    } else {
        crashed = 1;
    }
    vleer_fp_jump = outer;
    return crashed;
}

static int vleer_fp_log_on(void)
{
    static int on = -1;
    if (on < 0) {
        const char *v = getenv("VLEER_FAIRPLAY_LOG");
        on = v && *v && *v != '0';
    }
    return on;
}

int vleer_fp_log_write(int prio, const char *tag, const char *text)
{
    if (vleer_fp_log_on())
        fprintf(stderr, "[android %d %s] %s\n", prio, tag ? tag : "", text ? text : "");
    return 0;
}

int vleer_fp_log_print(int prio, const char *tag, const char *fmt, ...)
{
    char buf[2048];
    va_list ap;
    if (!vleer_fp_log_on())
        return 0;
    va_start(ap, fmt);
    vsnprintf(buf, sizeof buf, fmt ? fmt : "", ap);
    va_end(ap);
    return vleer_fp_log_write(prio, tag, buf);
}

int vleer_fp_log_vprint(int prio, const char *tag, const char *fmt, va_list ap)
{
    char buf[2048];
    if (!vleer_fp_log_on())
        return 0;
    vsnprintf(buf, sizeof buf, fmt ? fmt : "", ap);
    return vleer_fp_log_write(prio, tag, buf);
}

int vleer_fp_log_buf_write(int buf, int prio, const char *tag, const char *text)
{
    (void)buf;
    return vleer_fp_log_write(prio, tag, text);
}

int vleer_fp_log_buf_print(int buf, int prio, const char *tag, const char *fmt, ...)
{
    va_list ap;
    (void)buf;
    va_start(ap, fmt);
    int r = vleer_fp_log_vprint(prio, tag, fmt, ap);
    va_end(ap);
    return r;
}

int vleer_fp_log_loggable(int prio, const char *tag, int def)
{
    (void)prio;
    (void)tag;
    (void)def;
    return vleer_fp_log_on();
}

#if defined(__aarch64__) && !defined(__APPLE__)
/* Where converted libraries keep x18 when they are tested on Linux. */
static __thread unsigned long vleer_fp_x18;

long vleer_fp_x18_offset(void)
{
    return (char *)&vleer_fp_x18 - (char *)__builtin_thread_pointer();
}
#endif
