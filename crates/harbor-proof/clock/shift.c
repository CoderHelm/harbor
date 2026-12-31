/* Moves the wall clock of a program by the number of seconds in a shared file. Every program that
 * is loaded with it and reads the same file has the same time. Timers and waiting are left alone,
 * so a lock that never comes free is still found. With PROOF_FILES a file that was written has that
 * time as well. Otherwise the disk would say another year than the program. One that is still open
 * has the time of the disk until then, so it is shown as written just now. The second number in the
 * shared file is how many milliseconds each file that was written stays open longer. */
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

static volatile int64_t *shared; /* the seconds, and the milliseconds a file stays open */
static int files;

/* A program that would run on the real time instead must not run at all. */
__attribute__((constructor)) static void start(void) {
    const char *path = getenv("PROOF_CLOCK");
    int file = path ? open(path, O_RDONLY) : -1;
    if (file < 0) _exit(97);
    void *at = mmap(0, 2 * sizeof(int64_t), PROT_READ, MAP_SHARED, file, 0);
    close(file);
    if (at == MAP_FAILED) _exit(97);
    shared = at;
    files = getenv("PROOF_FILES") != 0;
}

/* Whether a file on the disk was opened to be written. */
static int written(int file) {
    struct stat about;
    int how = fcntl(file, F_GETFL);
    return how != -1 && (how & O_ACCMODE) != O_RDONLY && !fstat(file, &about) && S_ISREG(about.st_mode);
}

static void wait_open(void) {
    int64_t ms = shared[1];
    struct timespec longer = {ms / 1000, ms % 1000 * 1000000};
    if (ms > 0) nanosleep(&longer, 0);
}

/* Before a file that was written is closed. */
static void date(int file, struct timespec now) {
    struct timespec both[2] = {now, now};
    if (futimens(file, both)) _exit(98);
}

/* What was not dated yet is years behind the moved time, and no more than a moment ahead of the real one. */
static int64_t undated(int64_t seconds, struct timespec real) {
    return files && *shared > 31536000 && seconds <= real.tv_sec + 60 ? *shared : 0;
}

#ifdef __APPLE__
static int moved(clockid_t which, struct timespec *out) {
    int failed = clock_gettime(which, out);
    if (!failed && shared && which == CLOCK_REALTIME) out->tv_sec += *shared;
    return failed;
}

static int dated(int file) {
    struct timespec now;
    if (files && written(file)) {
        wait_open();
        if (!moved(CLOCK_REALTIME, &now)) date(file, now);
    }
    return close(file);
}

static int shown(int failed, struct stat *about) {
    struct timespec real;
    if (!failed && S_ISREG(about->st_mode) && !clock_gettime(CLOCK_REALTIME, &real))
        about->st_mtimespec.tv_sec += undated(about->st_mtimespec.tv_sec, real);
    return failed;
}
static int shown_path(const char *path, struct stat *about) { return shown(stat(path, about), about); }
static int shown_link(const char *path, struct stat *about) { return shown(lstat(path, about), about); }
static int shown_file(int file, struct stat *about) { return shown(fstat(file, about), about); }
static int shown_at(int at, const char *path, struct stat *about, int how) { return shown(fstatat(at, path, about, how), about); }

__attribute__((used, section("__DATA,__interpose"))) static struct {
    const void *ours, *theirs;
} swap[] = {{(const void *)moved, (const void *)clock_gettime}, {(const void *)dated, (const void *)close},
          {(const void *)shown_path, (const void *)stat}, {(const void *)shown_link, (const void *)lstat},
          {(const void *)shown_file, (const void *)fstat}, {(const void *)shown_at, (const void *)fstatat}};
#else
int clock_gettime(clockid_t which, struct timespec *out) {
    int failed = (int)syscall(SYS_clock_gettime, which, out);
    if (!failed && shared && (which == CLOCK_REALTIME || which == CLOCK_REALTIME_COARSE)) out->tv_sec += *shared;
    return failed;
}

int close(int file) {
    struct timespec now;
    if (files && written(file)) {
        wait_open();
        if (!clock_gettime(CLOCK_REALTIME, &now)) date(file, now);
    }
    return (int)syscall(SYS_close, file);
}

int statx(int at, const char *restrict path, int how, unsigned int what, struct statx *restrict out) {
    struct timespec real;
    int failed = (int)syscall(SYS_statx, at, path, how, what, out);
    if (!failed && S_ISREG(out->stx_mode) && !syscall(SYS_clock_gettime, CLOCK_REALTIME, &real))
        out->stx_mtime.tv_sec += undated(out->stx_mtime.tv_sec, real);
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
