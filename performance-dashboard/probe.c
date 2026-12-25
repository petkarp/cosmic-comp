// SPDX-License-Identifier: GPL-3.0-only
// One input-transparent, nearly invisible pixel per output. Count presentations,
// not requests. Exit on hotplug so the dashboard can rediscover the outputs.
#define _GNU_SOURCE
#include <wayland-client.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>
#include <time.h>
#include <inttypes.h>
#include <errno.h>
#include "layer.h"
#include "present.h"

static struct wl_compositor *compositor;
static struct wl_shm *shm;
static struct zwlr_layer_shell_v1 *shell;
static struct wp_presentation *presentation;
static int count, running;
static const char *latency_output;
static int monotonic_clock, intervals;
static uint64_t committed, period;
struct output {
    uint32_t id;
    char name[80];
    struct wl_output *output;
    struct wl_surface *surface;
    struct wl_buffer *pixels[2];
    int next, frames, late;
    uint64_t first, previous, worst;
};
static struct output outputs[16];

static void presented(void *data, struct wp_presentation_feedback *fb,
        uint32_t high, uint32_t low, uint32_t nano, uint32_t refresh,
        uint32_t seq_hi, uint32_t seq_lo, uint32_t flags) {
    struct output *o = data;
    wp_presentation_feedback_destroy(fb);
    uint64_t now = (((uint64_t)high << 32) | low) * 1000000000 + nano;
    if (latency_output) {
        if (!refresh || now <= o->previous || now < committed) exit(2);
        printf("%s,%" PRIu64 ",%" PRIu64 ",%u,%u,%u\n",
               o->name, committed, now, refresh, seq_lo, flags);
        period = refresh;
        o->previous = now;
        ++o->frames;
        return;
    }
    if (now <= o->previous) return;
    if (!o->previous) o->first = now;
    else {
        uint64_t gap = now - o->previous;
        if (intervals) {
            printf("%s %" PRIu64 " %u %u\n", o->name, gap, refresh, flags);
            o->previous = now;
            return;
        }
        o->frames++;
        if (gap > o->worst) o->worst = gap;
        if (refresh && gap > refresh * 3ULL / 2) o->late++;
    }
    o->previous = now;
    if (now - o->first >= 990000000) {
        printf("%s %.2f %d %.2f %.2f\n", o->name,
            o->frames * 1e9 / (now - o->first), o->late,
            o->worst / 1e6, refresh ? 1e9 / refresh : 0);
        o->first = now;
        o->frames = o->late = o->worst = 0;
    }
}
static void discarded(void *data, struct wp_presentation_feedback *fb) {
    wp_presentation_feedback_destroy(fb);
    if (latency_output) exit(2);
}
static void sync_output(void *d, struct wp_presentation_feedback *f, struct wl_output *o) {}
static const struct wp_presentation_feedback_listener feedback = {sync_output, presented, discarded};
static void draw(void *data, struct wl_callback *cb, uint32_t time);
static const struct wl_callback_listener frame = {draw};
static void draw(void *data, struct wl_callback *cb, uint32_t time) {
    struct output *o = data;
    if (cb) wl_callback_destroy(cb);
    wl_surface_attach(o->surface, o->pixels[o->next ^= 1], 0, 0);
    wl_surface_damage(o->surface, 0, 0, 1, 1);
    wp_presentation_feedback_add_listener(wp_presentation_feedback(presentation, o->surface), &feedback, o);
    if (latency_output) {
        struct timespec ts;
        if (clock_gettime(CLOCK_MONOTONIC, &ts)) exit(2);
        committed = ts.tv_sec * 1000000000ULL + ts.tv_nsec;
    } else {
        wl_callback_add_listener(wl_surface_frame(o->surface), &frame, o);
    }
    wl_surface_commit(o->surface);
}
static void configure(void *data, struct zwlr_layer_surface_v1 *layer, uint32_t serial,
        uint32_t w, uint32_t h) {
    struct output *o = data;
    zwlr_layer_surface_v1_ack_configure(layer, serial);
    if (!o->pixels[0]) {
        int fd = memfd_create("fps", MFD_CLOEXEC);
        const uint32_t pixels[] = {0x01000000, 0x01010101};
        if (fd < 0 || write(fd, pixels, sizeof pixels) != sizeof pixels) exit(1);
        struct wl_shm_pool *pool = wl_shm_create_pool(shm, fd, sizeof pixels);
        for (int i = 0; i < 2; i++)
            o->pixels[i] = wl_shm_pool_create_buffer(pool, i*4, 1, 1, 4, WL_SHM_FORMAT_ARGB8888);
        wl_shm_pool_destroy(pool);
        close(fd);
        draw(o, NULL, 0);
    } else wl_surface_commit(o->surface);
}
static void closed(void *d, struct zwlr_layer_surface_v1 *l) { exit(0); }
static const struct zwlr_layer_surface_v1_listener layer_events = {configure, closed};
static void name(void *d, struct wl_output *o, const char *s) {
    struct output *out = d;
    snprintf(out->name, sizeof out->name, "%s", s);
}
static void geometry(void *d, struct wl_output *o, int32_t x, int32_t y, int32_t w, int32_t h,
                     int32_t sub, const char *make, const char *model, int32_t t) {}
static void mode(void *d, struct wl_output *o, uint32_t f, int32_t w, int32_t h, int32_t r) {}
static void done(void *d, struct wl_output *o) {}
static void scale(void *d, struct wl_output *o, int32_t s) {}
static void desc(void *d, struct wl_output *o, const char *s) {}
static const struct wl_output_listener output_events = {geometry, mode, done, scale, name, desc};
static void clock_id(void *d, struct wp_presentation *p, uint32_t id) {
    monotonic_clock = id == CLOCK_MONOTONIC;
}
static const struct wp_presentation_listener clocks = {clock_id};
static void bind_global(void *d, struct wl_registry *r, uint32_t id, const char *type, uint32_t v) {
    if (!strcmp(type, "wl_compositor")) compositor = wl_registry_bind(r,id,&wl_compositor_interface,1);
    else if (!strcmp(type, "wl_shm")) shm = wl_registry_bind(r,id,&wl_shm_interface,1);
    else if (!strcmp(type, "zwlr_layer_shell_v1")) shell = wl_registry_bind(r,id,&zwlr_layer_shell_v1_interface,1);
    else if (!strcmp(type, "wp_presentation")) {
        presentation = wl_registry_bind(r,id,&wp_presentation_interface,1);
        wp_presentation_add_listener(presentation, &clocks, NULL);
    } else if (!strcmp(type, "wl_output") && count < 16) {
        if (running) exit(0);
        struct output *o = &outputs[count++];
        o->id = id;
        snprintf(o->name,sizeof o->name,"Output-%d", count);
        o->output = wl_registry_bind(r,id,&wl_output_interface,v<4?v:4);
        wl_output_add_listener(o->output, &output_events, o);
    }
}
static void removed(void *d, struct wl_registry *r, uint32_t id) {
    for (int i=0;i<count;i++) if (outputs[i].id==id) exit(0);
}
static const struct wl_registry_listener registry_events = {bind_global, removed};
int main(int argc, char **argv) {
    if (argc == 3 && !strcmp(argv[1], "--latency")) latency_output = argv[2];
    else if (argc == 2 && !strcmp(argv[1], "--intervals")) intervals = 1;
    else if (argc != 1) return 2;
    setlinebuf(stdout);
    struct wl_display *display = wl_display_connect(NULL);
    if (!display) return 1;
    wl_registry_add_listener(wl_display_get_registry(display), &registry_events, NULL);
    if (wl_display_roundtrip(display)<0 || !count || !compositor || !shell || !shm || !presentation) return 1;
    if (latency_output && (wl_display_roundtrip(display)<0 || !monotonic_clock)) return 2;
    struct output *selected = NULL;
    running = 1;
    for (int i=0;i<count;i++) {
        struct output *o = &outputs[i];
        if (latency_output && strcmp(latency_output, o->name)) continue;
        selected = o;
        o->surface = wl_compositor_create_surface(compositor);
        struct wl_region *empty = wl_compositor_create_region(compositor);
        wl_surface_set_input_region(o->surface, empty);
        wl_region_destroy(empty);
        struct zwlr_layer_surface_v1 *l = zwlr_layer_shell_v1_get_layer_surface(shell,
            o->surface, o->output, ZWLR_LAYER_SHELL_V1_LAYER_OVERLAY, "cosmic-performance-probe");
        zwlr_layer_surface_v1_set_size(l, 1, 1);
        zwlr_layer_surface_v1_set_anchor(l, ZWLR_LAYER_SURFACE_V1_ANCHOR_TOP | ZWLR_LAYER_SURFACE_V1_ANCHOR_LEFT);
        zwlr_layer_surface_v1_set_exclusive_zone(l, -1);
        zwlr_layer_surface_v1_add_listener(l, &layer_events, o);
        wl_surface_commit(o->surface);
    }
    if (latency_output) {
        if (!selected) return 2;
        puts("output,commit_ns,presented_ns,refresh_ns,sequence,flags");
        // One warmup, then four repeats of 16 phases at three idle intervals.
        for (int i = 0; i <= 192; ++i) {
            while (selected->frames <= i)
                if (wl_display_dispatch(display) < 0) return 2;
            if (i == 192) break;
            unsigned slot = (i * 7) % 16;
            unsigned periods = 1 + ((i / 16 + slot) % 3) * 3;
            uint64_t target = selected->previous + periods * period + (2 * slot + 1) * period / 32;
            struct timespec deadline = {target / 1000000000, target % 1000000000};
            int err;
            do {
                err = clock_nanosleep(CLOCK_MONOTONIC, TIMER_ABSTIME, &deadline, NULL);
            } while (err == EINTR);
            if (err) return 2;
            draw(selected, NULL, 0);
        }
        return 0;
    }
    while (wl_display_dispatch(display) >= 0) {}
    return 0;
}
