// Nrl, the Cascade native rendering library, for C. Link with libnrl (cdylib or staticlib from `cargo build -p nrl`).
// Colors are 0xRRGGBBAA. Every handle from a _new/_open/_load/_system call is freed with its _free/_close call.

#ifndef NRL_H
#define NRL_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct NrlPixmap NrlPixmap;
typedef struct NrlPath NrlPath;
typedef struct NrlFont NrlFont;
typedef struct NrlWindow NrlWindow;
typedef struct NrlTree NrlTree;

typedef struct NrlEvent {
  // 1 move, 2 down, 3 up, 4 scroll, 5 key, 6 text, 7 resize, 8 modifiers, 9 paste, 10 IME composition,
  //     11 touch, 12 pinch, 13 accessibility action, 14 file drag, 15 right or middle button, 16 scale factor, 17 window focus
  int kind;
  // the pointer, or the new size for resize
  float x, y;
  // scroll lines, or pinch scale
  // key: 1 backspace, 2 delete, 3 enter, 4 left, 5 right, 6 home, 7 end, 8 tab, 9 escape, 10 up, 11 down,
  //     12 page up, 13 page down, 14 a character with Ctrl/Alt/Cmd (in text).
  //     modifiers: bits 1 shift, 2 ctrl, 4 alt, 8 meta. composition: caret character offset. touch: 0 start, 1 move, 2 end.
  //     action: 1 click, 2 focus, 3 increment, 4 decrement, 5 set value (in text).
  //     file drag: x/y the point; key 0 enter, 1 over, 2 leave, 3 drop (delta = number of paths, read them with
  //     nrl_window_dropped_file).
  //     button (15): key 1 right, 2 middle; delta 1 pressed, 0 released. scale (16): delta is the new scale factor.
  //     Modifiers are not repeated on key or text: a modifiers event (kind 8) comes before them.
  float delta;
  int key;
  char text[32];
  // touch finger, or accessibility node
  uint64_t id;
} NrlEvent;

NrlPixmap* nrl_pixmap_new(uint32_t width, uint32_t height);
void nrl_pixmap_free(NrlPixmap* pixmap);
const uint8_t* nrl_pixmap_pixels(NrlPixmap* pixmap);
void nrl_pixmap_clear(NrlPixmap* pixmap, uint32_t rgba);
int nrl_pixmap_save_png(NrlPixmap* pixmap, const char* path);

void nrl_fill_rect(NrlPixmap* pixmap, float x, float y, float w, float h, float radius, uint32_t rgba);
void nrl_fill_circle(NrlPixmap* pixmap, float x, float y, float radius, uint32_t rgba);

NrlPath* nrl_path_new(void);
void nrl_path_free(NrlPath* path);
void nrl_path_move_to(NrlPath* path, float x, float y);
void nrl_path_line_to(NrlPath* path, float x, float y);
void nrl_path_quad_to(NrlPath* path, float cx, float cy, float x, float y);
void nrl_path_cubic_to(NrlPath* path, float c1x, float c1y, float c2x, float c2y, float x, float y);
void nrl_path_close(NrlPath* path);
void nrl_fill_path(NrlPixmap* pixmap, NrlPath* path, uint32_t rgba);
void nrl_stroke_path(NrlPixmap* pixmap, NrlPath* path, float width, uint32_t rgba);

NrlFont* nrl_font_system(void);
NrlFont* nrl_font_load(const char* path);
void nrl_font_free(NrlFont* font);
float nrl_draw_text(NrlPixmap* pixmap, NrlFont* font, float size, float x, float y, const char* utf8, uint32_t rgba);
float nrl_measure_text(NrlFont* font, float size, const char* utf8);

NrlWindow* nrl_window_open(const char* title, uint32_t width, uint32_t height);
void nrl_window_close(NrlWindow* window);
void nrl_window_present(NrlWindow* window, NrlPixmap* pixmap);
void nrl_window_size(NrlWindow* window, uint32_t* width, uint32_t* height);
// 1: an event was written; 0: none waiting (block = 0); -1: the window was closed.
int nrl_window_poll(NrlWindow* window, NrlEvent* event, int block);
// Copies the clipboard text (NUL-terminated, whole characters) and returns its full byte length; -1 when none.
intptr_t nrl_window_clipboard(NrlWindow* window, char* out, size_t capacity);
void nrl_window_set_clipboard(NrlWindow* window, const char* utf8);
// Lets pixels with alpha 0 in the background show what is behind the window. Returns 1 if the platform did it, 0 if the
//   window stays opaque.
int nrl_window_set_transparent(NrlWindow* window, int on);
// Copies path `index` of the last file drop (NUL-terminated) and returns its full byte length; -1 when there is none.
intptr_t nrl_window_dropped_file(NrlWindow* window, size_t index, char* out, size_t capacity);
// The native window to embed a child view into: kind 1 HWND (Win32), 2 X11 Window id, 3 NSWindow (Cocoa). Returns 0 with
//   kind and value written, or -1 with kind 0 when the platform has none (Wayland).
int nrl_window_handle(NrlWindow* window, uint32_t* kind, uint64_t* value);
// Turns the window's own file drop target on (1) or off (0). Off when a webview takes drops itself. Returns 1 when the
//   platform did it, 0 when it has no window-level drop target.
int nrl_window_accept_files(NrlWindow* window, int on);

NrlTree* nrl_tree_new(void);
void nrl_tree_free(NrlTree* tree);
// Applies a JSON array of ops: ["c",id,kind], ["s",id,prop,value|null], ["i",parent,id,before|0], ["r",id],
//   ["l",id,event,1|0], ["x",id,command,arg]. Returns 0, or -1 when the text or an op does not fit; earlier ops stay.
int nrl_tree_apply(NrlTree* tree, const uint8_t* json, size_t len);
size_t nrl_tree_node_count(NrlTree* tree);
// Lays out and paints the tree (props: direction row|column|stack, width/height px or "NN%", padding/margin/absolute/fixed
//   [t,r,b,l], gap, radius, background/color/borderColor 0xRRGGBBAA, border px; kinds div, root, text). Free the pixmap with
//   nrl_pixmap_free. Null when there is no root.
NrlPixmap* nrl_tree_render(NrlTree* tree, NrlFont* font, float width, float height, float scale, uint32_t rgba);
// Writes node id's frame of the last render (x, y, width, height). Returns 0, or -1 when it was not drawn.
int nrl_tree_frame(NrlTree* tree, uint64_t id, float* out);
// Scroll readback for node id of the last render: out gets scrollTop, scrollLeft (always 0), scrollHeight, scrollWidth. Returns 0, or -1 when it was not drawn.
int nrl_tree_scroll(NrlTree* tree, uint64_t id, float* out);
// Input for the last render: phase 0 move, 1 down, 2 up, 3 cancel; button 0 left, 1 middle, 2 right; buttons a bit mask;
//   now in seconds (double clicks). Events are read with nrl_tree_next_event.
int nrl_tree_pointer(NrlTree* tree, int phase, float x, float y, int button, int buttons, double now);
int nrl_tree_wheel(NrlTree* tree, float dx, float dy, float x, float y);
// key: DOM key name ("Enter", "a"); code: DOM code ("KeyA"); modifiers bits 1 shift, 2 ctrl, 4 alt, 8 meta. Goes to the focused node.
int nrl_tree_key(NrlTree* tree, const char* key, const char* code, int up, int modifiers);
// Modifiers (bits as above) that pointer events carry until the next call.
int nrl_tree_modifiers(NrlTree* tree, int modifiers);
// Copies the next event as JSON [id,"name",args] (NUL-terminated) and removes it. Returns its length; 0 when none;
//   -1 when capacity is too small (it stays queued). Events: pointer, click, dblclick, contextmenu, wheel, key, focus, blur, scroll.
intptr_t nrl_tree_next_event(NrlTree* tree, char* out, size_t capacity);

#ifdef __cplusplus
}
#endif

#endif
