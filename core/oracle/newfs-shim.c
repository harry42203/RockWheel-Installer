/*
 * The newfs_msdos oracle's shim: Apple's own newfs_msdos (a copy of the
 * x86_64 slice of /sbin/newfs_msdos, ad-hoc signed, run under Rosetta with
 * DYLD_INSERT_LIBRARIES) formats a regular file as if it were a partition.
 * Only the file named by ORACLE_IMG is made to look like a disk: a character
 * device whose ioctls answer the partition's offset (ORACLE_BASE bytes), its
 * sector size (ORACLE_BPS) and its block count (the file's size). Nothing can
 * reach a device: any open() under /dev other than /dev/null is refused, and
 * so is any posix_spawn() (wipefs would start xartutil for a "disk" name).
 * The clock is fixed (ORACLE_TIME seconds, ORACLE_USEC), and every write to
 * the image is logged to ORACLE_LOG as "offset length".
 */
#include <errno.h>
#include <fcntl.h>
#include <spawn.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/disk.h>
#include <sys/ioctl.h>
#include <sys/stat.h>
#include <sys/time.h>
#include <unistd.h>

#ifndef DKIOCGETBASE
#define DKIOCGETBASE _IOR('d', 73, uint64_t)
#endif

#define DYLD_INTERPOSE(_replacement, _replacee) \
    __attribute__((used)) static struct { const void *replacement; const void *replacee; } _interpose_##_replacee \
        __attribute__((section("__DATA,__interpose"))) = { (const void *)(unsigned long)&_replacement, (const void *)(unsigned long)&_replacee };

static int img_fd = -1;

static uint64_t env_u64(const char *k, uint64_t d) {
    const char *v = getenv(k);
    return v ? strtoull(v, NULL, 10) : d;
}

static void note(off_t off, size_t len) {
    const char *p = getenv("ORACLE_LOG");
    if (!p) return;
    FILE *f = fopen(p, "a");
    if (!f) return;
    fprintf(f, "%lld %zu\n", (long long)off, len);
    fclose(f);
}

static int my_open(const char *path, int flags, ...) {
    mode_t mode = 0;
    if (flags & O_CREAT) {
        va_list ap;
        va_start(ap, flags);
        mode = (mode_t)va_arg(ap, int);
        va_end(ap);
    }
    if (path && strncmp(path, "/dev/", 5) == 0 && strcmp(path, "/dev/null") != 0) {
        errno = EPERM;
        return -1;
    }
    int fd = open(path, flags, mode);
    const char *img = getenv("ORACLE_IMG");
    if (fd >= 0 && img && strcmp(path, img) == 0) img_fd = fd;
    return fd;
}
DYLD_INTERPOSE(my_open, open)

static int my_fstat(int fd, struct stat *st) {
    int r = fstat(fd, st);
    if (r == 0 && fd == img_fd && img_fd >= 0) st->st_mode = (st->st_mode & ~S_IFMT) | S_IFCHR;
    return r;
}
DYLD_INTERPOSE(my_fstat, fstat)

static int my_ioctl(int fd, unsigned long req, ...) {
    va_list ap;
    va_start(ap, req);
    void *arg = va_arg(ap, void *);
    va_end(ap);
    if (fd != img_fd || img_fd < 0) return ioctl(fd, req, arg);
    uint32_t bps = (uint32_t)env_u64("ORACLE_BPS", 512);
    struct stat st;
    switch (req) {
    case DKIOCGETBASE: *(uint64_t *)arg = env_u64("ORACLE_BASE", 0); return 0;
    case DKIOCGETBLOCKSIZE: *(uint32_t *)arg = bps; return 0;
    case DKIOCGETPHYSICALBLOCKSIZE: *(uint32_t *)arg = bps; return 0;
    case DKIOCGETBLOCKCOUNT:
        if (fstat(fd, &st) != 0) return -1;
        *(uint64_t *)arg = (uint64_t)st.st_size / bps;
        return 0;
    case DKIOCUNMAP:
    case DKIOCSYNCHRONIZECACHE: return 0;
    default: errno = ENOTTY; return -1;
    }
}
DYLD_INTERPOSE(my_ioctl, ioctl)

static ssize_t my_pwrite(int fd, const void *buf, size_t n, off_t off) {
    if (fd == img_fd && img_fd >= 0) note(off, n);
    return pwrite(fd, buf, n, off);
}
DYLD_INTERPOSE(my_pwrite, pwrite)

static ssize_t my_write(int fd, const void *buf, size_t n) {
    if (fd == img_fd && img_fd >= 0) note(lseek(fd, 0, SEEK_CUR), n);
    return write(fd, buf, n);
}
DYLD_INTERPOSE(my_write, write)

static int my_gettimeofday(struct timeval *tv, void *tz) {
    (void)tz;
    tv->tv_sec = (time_t)env_u64("ORACLE_TIME", 1795000000);
    tv->tv_usec = (suseconds_t)env_u64("ORACLE_USEC", 123456);
    return 0;
}
DYLD_INTERPOSE(my_gettimeofday, gettimeofday)

static int my_posix_spawn(pid_t *pid, const char *path, const posix_spawn_file_actions_t *fa,
                          const posix_spawnattr_t *attr, char *const argv[], char *const envp[]) {
    (void)pid; (void)path; (void)fa; (void)attr; (void)argv; (void)envp;
    return EPERM;
}
DYLD_INTERPOSE(my_posix_spawn, posix_spawn)
