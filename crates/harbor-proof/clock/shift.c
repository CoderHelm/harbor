/* Moves the wall clock of a program by the number of seconds in a shared file. Every program that
 * is loaded with it and reads the same file has the same time. Timers and waiting are left alone,
 * so a lock that never comes free is still found. */
#define _GNU_SOURCE
#include <fcntl.h>
#include <stdint.h>
#include <stdlib.h>
#include <sys/mman.h>
#include <sys/time.h>
#include <time.h>
#include <unistd.h>
#ifdef __linux__
#include <sys/syscall.h>
#endif

static volatile int64_t *shared;

/* A program that would run on the real time instead must not run at all. */
__attribute__((constructor)) static void start(void) {
    const char *path = getenv("PROOF_CLOCK");
    int file = path ? open(path, O_RDONLY) : -1;
    if (file < 0) _exit(97);
    void *at = mmap(0, sizeof(int64_t), PROT_READ, MAP_SHARED, file, 0);
    close(file);
    if (at == MAP_FAILED) _exit(97);
    shared = at;
}

#ifdef __APPLE__
static int moved(clockid_t which, struct timespec *out) {
    int failed = clock_gettime(which, out);
    if (!failed && shared && which == CLOCK_REALTIME) out->tv_sec += *shared;
    return failed;
}

__attribute__((used, section("__DATA,__interpose"))) static struct {
    const void *ours, *theirs;
} swap[] = {{(const void *)moved, (const void *)clock_gettime}};
#else
int clock_gettime(clockid_t which, struct timespec *out) {
    int failed = (int)syscall(SYS_clock_gettime, which, out);
    if (!failed && shared && (which == CLOCK_REALTIME || which == CLOCK_REALTIME_COARSE)) out->tv_sec += *shared;
    return failed;
}

int gettimeofday(struct timeval *restrict out, void *restrict zone) {
    struct timespec now;
    (void)zone;
    clock_gettime(CLOCK_REALTIME, &now);
    out->tv_sec = now.tv_sec;
    out->tv_usec = now.tv_nsec / 1000;
    return 0;
}

time_t time(time_t *out) {
    struct timespec now;
    clock_gettime(CLOCK_REALTIME, &now);
    if (out) *out = now.tv_sec;
    return now.tv_sec;
}
#endif
