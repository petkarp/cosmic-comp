// Read-only sample of DRM vblank timestamps at userspace wakeup.
#include <fcntl.h>
#include <stdio.h>
#include <time.h>
#include <unistd.h>
#include <stdint.h>
#include <xf86drm.h>
#include <xf86drmMode.h>

int main(int argc, char **argv) {
    if (argc != 2) return 1;
    int fd = open(argv[1], O_RDONLY | O_CLOEXEC);
    uint64_t mono = 0;
    if (fd < 0 || drmGetCap(fd, DRM_CAP_TIMESTAMP_MONOTONIC, &mono) || !mono) {
        perror("monotonic DRM timestamp unavailable");
        return 1;
    }
    drmModeRes *r = drmModeGetResources(fd);
    if (!r) { perror("drmModeGetResources"); return 1; }
    for (int i = 0; i < r->count_crtcs; i++) {
        drmModeCrtc *c = drmModeGetCrtc(fd, r->crtcs[i]);
        if (!c) continue;
        if (c->mode_valid) {
            int early = 0;
            int64_t min = INT64_MAX, max = INT64_MIN;
            for (int j = 0; j < 600; j++) {
                drmVBlank v = {0};
                v.request.type = DRM_VBLANK_RELATIVE | (i << DRM_VBLANK_HIGH_CRTC_SHIFT);
                v.request.sequence = 1;
                if (drmWaitVBlank(fd, &v)) { perror("drmWaitVBlank"); return 1; }
                struct timespec now;
                clock_gettime(CLOCK_MONOTONIC, &now);
                int64_t ns = (now.tv_sec - v.reply.tval_sec) * 1000000000LL
                             + now.tv_nsec - v.reply.tval_usec * 1000LL;
                early += ns < 0;
                if (ns < min) min = ns;
                if (ns > max) max = ns;
            }
            printf("%s early=%d/600 wake minus timestamp=[%ld,%ld] ns\n",
                   c->mode.name, early, (long)min, (long)max);
            fflush(stdout);
        }
        drmModeFreeCrtc(c);
    }
    drmModeFreeResources(r);
    close(fd);
}
