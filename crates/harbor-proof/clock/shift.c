/* Moves the wall clock of a program by the number of seconds in a shared file. Every program that
 * is loaded with it and reads the same file has the same time. Timers and waiting are left alone,
 * so a lock that never comes free is still found. With PROOF_FILES a file that was written has that
 * time as well. Otherwise the disk would say another year than the program. */
#define _GNU_SOURCE
#include <fcntl.h>
#include <stdint.h>
#include <stdlib.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <sys/time.h>
#include <time.h>
#include <unistd.h>
#ifdef __linux__
#include <sys/syscall.h>
#endif

static volatile int64_t *shared;
static int files;

/* A program that would run on the real time instead must not run at all. */
__attribute__((constructor)) static void start(void) {
    const char *path = getenv("PROOF_CLOCK");
    int file = path ? open(path, O_RDONLY) : -1;
    if (file < 0) _exit(97);
    void *at = mmap(0, sizeof(int64_t), PROT_READ, MAP_SHARED, file, 0);
    close(file);
    if (at == MAP_FAILED) _exit(97);
    shared = at;
    files = getenv("PROOF_FILES") != 0;
}

/* Before a file that was written is closed. Whatever is no file on the disk is left alone. */
static void date(int file, struct timespec now) {
    struct stat about;
    int how = fcntl(file, F_GETFL);
    if (how == -1 || (how & O_ACCMODE) == O_RDONLY || fstat(file, &about) || !S_ISREG(about.st_mode)) return;
    struct timespec both[2] = {now, now};
    if (futimens(file, both)) _exit(98);
}

#ifdef __APPLE__
static int moved(clockid_t which, struct timespec *out) {
    int failed = clock_gettime(which, out);
    if (!failed && shared && which == CLOCK_REALTIME) out->tv_sec += *shared;
    return failed;
}

static int dated(int file) {
    struct timespec now;
    if (files && !moved(CLOCK_REALTIME, &now)) date(file, now);
    return close(file);
}

__attribute__((used, section("__DATA,__interpose"))) static struct {
    const void *ours, *theirs;
} swap[] = {{(const void *)moved, (const void *)clock_gettime}, {(const void *)dated, (const void *)close}};
#else
int clock_gettime(clockid_t which, struct timespec *out) {
    int failed = (int)syscall(SYS_clock_gettime, which, out);
    if (!failed && shared && (which == CLOCK_REALTIME || which == CLOCK_REALTIME_COARSE)) out->tv_sec += *shared;
    return failed;
}

int close(int file) {
    struct timespec now;
    if (files && !clock_gettime(CLOCK_REALTIME, &now)) date(file, now);
    return (int)syscall(SYS_close, file);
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
