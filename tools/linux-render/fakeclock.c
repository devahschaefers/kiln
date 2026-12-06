// LD_PRELOAD shim that pins the wall clock for renders (render.sh builds it).
//
// CLOCK_REALTIME (and gettimeofday/time) start at $KILN_FAKE_EPOCH (Unix
// seconds) when the process loads and then advance with CLOCK_MONOTONIC, so
// timers and animations behave normally but "today", "2:32 PM" and the demo
// mailbox's relative dates come out the same on every run. Monotonic and CPU
// clocks are untouched. No app code is changed; unset LD_PRELOAD to get the
// real clock back (render.sh: RENDER_CLOCK=real).
#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdlib.h>
#include <sys/time.h>
#include <time.h>

typedef int (*clock_gettime_fn)(clockid_t, struct timespec *);

static clock_gettime_fn real_clock_gettime;
static struct timespec start_mono;
static long long fake_epoch = -1;

static void init(void) {
    if (real_clock_gettime) return;
    real_clock_gettime = (clock_gettime_fn)dlsym(RTLD_NEXT, "clock_gettime");
    const char *e = getenv("KILN_FAKE_EPOCH");
    fake_epoch = e && *e ? atoll(e) : -1;
    real_clock_gettime(CLOCK_MONOTONIC, &start_mono);
}

static int fake_now(struct timespec *ts) {
    struct timespec now;
    real_clock_gettime(CLOCK_MONOTONIC, &now);
    long long ns = (now.tv_sec - start_mono.tv_sec) * 1000000000LL + (now.tv_nsec - start_mono.tv_nsec);
    ts->tv_sec = fake_epoch + ns / 1000000000LL;
    ts->tv_nsec = ns % 1000000000LL;
    return 0;
}

__attribute__((constructor)) static void kiln_fakeclock_init(void) { init(); }

int clock_gettime(clockid_t id, struct timespec *ts) {
    init();
    if (fake_epoch >= 0 && (id == CLOCK_REALTIME || id == CLOCK_REALTIME_COARSE)) return fake_now(ts);
    return real_clock_gettime(id, ts);
}

int gettimeofday(struct timeval *restrict tv, void *restrict tz) {
    (void)tz;
    struct timespec ts;
    clock_gettime(CLOCK_REALTIME, &ts);
    if (tv) {
        tv->tv_sec = ts.tv_sec;
        tv->tv_usec = ts.tv_nsec / 1000;
    }
    return 0;
}

time_t time(time_t *out) {
    struct timespec ts;
    clock_gettime(CLOCK_REALTIME, &ts);
    if (out) *out = ts.tv_sec;
    return ts.tv_sec;
}
