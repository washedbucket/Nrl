// Nrl for C++: RAII wrappers over nrl.h.
#pragma once
#include <memory>
#include <string>
#include "nrl.h"

namespace nrl {

struct PixmapDeleter { void operator()(NrlPixmap* p) const { nrl_pixmap_free(p); } };
struct FontDeleter { void operator()(NrlFont* f) const { nrl_font_free(f); } };
struct WindowDeleter { void operator()(NrlWindow* w) const { nrl_window_close(w); } };
struct PathDeleter { void operator()(NrlPath* p) const { nrl_path_free(p); } };

class Pixmap {
 public:
  Pixmap(uint32_t w, uint32_t h) : p_(nrl_pixmap_new(w, h)) {}
  NrlPixmap* get() const { return p_.get(); }
  void clear(uint32_t rgba) { nrl_pixmap_clear(get(), rgba); }
  void rect(float x, float y, float w, float h, uint32_t rgba, float radius = 0) { nrl_fill_rect(get(), x, y, w, h, radius, rgba); }
  void circle(float x, float y, float r, uint32_t rgba) { nrl_fill_circle(get(), x, y, r, rgba); }
  float text(NrlFont* font, float size, float x, float y, const std::string& s, uint32_t rgba) { return nrl_draw_text(get(), font, size, x, y, s.c_str(), rgba); }
  bool save_png(const std::string& path) { return nrl_pixmap_save_png(get(), path.c_str()) == 0; }
 private:
  std::unique_ptr<NrlPixmap, PixmapDeleter> p_;
};

class Path {
 public:
  Path() : p_(nrl_path_new()) {}
  NrlPath* get() const { return p_.get(); }
  Path& move_to(float x, float y) { nrl_path_move_to(get(), x, y); return *this; }
  Path& line_to(float x, float y) { nrl_path_line_to(get(), x, y); return *this; }
  Path& quad_to(float cx, float cy, float x, float y) { nrl_path_quad_to(get(), cx, cy, x, y); return *this; }
  Path& close() { nrl_path_close(get()); return *this; }
 private:
  std::unique_ptr<NrlPath, PathDeleter> p_;
};

using Font = std::unique_ptr<NrlFont, FontDeleter>;
inline Font system_font() { return Font(nrl_font_system()); }

class Window {
 public:
  Window(const std::string& title, uint32_t w, uint32_t h) : w_(nrl_window_open(title.c_str(), w, h)) {}
  explicit operator bool() const { return w_ != nullptr; }
  void present(const Pixmap& p) { nrl_window_present(w_.get(), p.get()); }
  int poll(NrlEvent& e, bool block) { return nrl_window_poll(w_.get(), &e, block ? 1 : 0); }
  std::string clipboard() {
    intptr_t n = nrl_window_clipboard(w_.get(), nullptr, 0);
    if (n < 0) return {};
    std::string s(static_cast<size_t>(n) + 1, '\0');
    nrl_window_clipboard(w_.get(), s.data(), s.size());
    s.resize(static_cast<size_t>(n));
    return s;
  }
  void set_clipboard(const std::string& text) { nrl_window_set_clipboard(w_.get(), text.c_str()); }
  bool set_transparent(bool on) { return nrl_window_set_transparent(w_.get(), on ? 1 : 0) != 0; }
  // Path `index` of the last file drop (poll returns kind 14 with key 3 for it).
  std::string dropped_file(size_t index) {
    intptr_t n = nrl_window_dropped_file(w_.get(), index, nullptr, 0);
    if (n < 0) return {};
    std::string s(static_cast<size_t>(n) + 1, '\0');
    nrl_window_dropped_file(w_.get(), index, s.data(), s.size());
    s.resize(static_cast<size_t>(n));
    return s;
  }
 private:
  std::unique_ptr<NrlWindow, WindowDeleter> w_;
};

}  // namespace nrl
