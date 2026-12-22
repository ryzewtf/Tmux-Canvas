// Lists Wayland toplevels as "<identifier>\t<app_id>\t<title>" via ext-foreign-toplevel-list-v1.
// The identifier is what `grim -T` takes. Built by scripts/screenshot.sh.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <wayland-client.h>
#include "ext-foreign-toplevel-list-v1-client-protocol.h"

struct tl {
    char *id, *app, *title;
};

static void h_closed(void *d, struct ext_foreign_toplevel_handle_v1 *h) { (void)d; (void)h; }
static void h_done(void *d, struct ext_foreign_toplevel_handle_v1 *h) { (void)d; (void)h; }
static void h_title(void *d, struct ext_foreign_toplevel_handle_v1 *h, const char *s) {
    (void)h; struct tl *t = d; free(t->title); t->title = strdup(s);
}
static void h_app(void *d, struct ext_foreign_toplevel_handle_v1 *h, const char *s) {
    (void)h; struct tl *t = d; free(t->app); t->app = strdup(s);
}
static void h_ident(void *d, struct ext_foreign_toplevel_handle_v1 *h, const char *s) {
    (void)h; struct tl *t = d; free(t->id); t->id = strdup(s);
}
static const struct ext_foreign_toplevel_handle_v1_listener h_l = {
    .closed = h_closed, .done = h_done, .title = h_title, .app_id = h_app, .identifier = h_ident,
};

#define MAX 256
static struct tl tls[MAX];
static int n;

static void l_toplevel(void *d, struct ext_foreign_toplevel_list_v1 *l,
                       struct ext_foreign_toplevel_handle_v1 *h) {
    (void)d; (void)l;
    if (n >= MAX) return;
    ext_foreign_toplevel_handle_v1_add_listener(h, &h_l, &tls[n++]);
}
static void l_finished(void *d, struct ext_foreign_toplevel_list_v1 *l) { (void)d; (void)l; }
static const struct ext_foreign_toplevel_list_v1_listener l_l = {
    .toplevel = l_toplevel, .finished = l_finished,
};

static struct ext_foreign_toplevel_list_v1 *list;
static void g_add(void *d, struct wl_registry *r, uint32_t name, const char *iface, uint32_t v) {
    (void)d; (void)v;
    if (strcmp(iface, ext_foreign_toplevel_list_v1_interface.name) == 0)
        list = wl_registry_bind(r, name, &ext_foreign_toplevel_list_v1_interface, 1);
}
static void g_rm(void *d, struct wl_registry *r, uint32_t name) { (void)d; (void)r; (void)name; }
static const struct wl_registry_listener g_l = {.global = g_add, .global_remove = g_rm};

int main(void) {
    struct wl_display *dpy = wl_display_connect(NULL);
    if (!dpy) { fprintf(stderr, "toplevels: no Wayland display\n"); return 1; }
    struct wl_registry *reg = wl_display_get_registry(dpy);
    wl_registry_add_listener(reg, &g_l, NULL);
    wl_display_roundtrip(dpy);
    if (!list) { fprintf(stderr, "toplevels: compositor lacks ext-foreign-toplevel-list-v1\n"); return 1; }
    ext_foreign_toplevel_list_v1_add_listener(list, &l_l, NULL);
    wl_display_roundtrip(dpy);
    wl_display_roundtrip(dpy);
    for (int i = 0; i < n; i++)
        printf("%s\t%s\t%s\n", tls[i].id ? tls[i].id : "", tls[i].app ? tls[i].app : "",
               tls[i].title ? tls[i].title : "");
    wl_display_disconnect(dpy);
    return 0;
}
