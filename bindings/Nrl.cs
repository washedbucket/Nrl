// Nrl for C#: P/Invoke over the C interface (libnrl.so / nrl.dll / libnrl.dylib).
using System;
using System.Runtime.InteropServices;

namespace Cascade.Nrl
{
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Ansi)]
    public struct NrlEvent
    {
        public int Kind;
        public float X, Y, Delta;
        public int Key;
        [MarshalAs(UnmanagedType.ByValArray, SizeConst = 32)] public byte[] Text;
        public ulong Id;
    }

    public static class Native
    {
        const string Lib = "nrl";
        [DllImport(Lib)] public static extern IntPtr nrl_pixmap_new(uint width, uint height);
        [DllImport(Lib)] public static extern void nrl_pixmap_free(IntPtr pixmap);
        [DllImport(Lib)] public static extern void nrl_pixmap_clear(IntPtr pixmap, uint rgba);
        [DllImport(Lib)] public static extern int nrl_pixmap_save_png(IntPtr pixmap, [MarshalAs(UnmanagedType.LPUTF8Str)] string path);
        [DllImport(Lib)] public static extern void nrl_fill_rect(IntPtr pixmap, float x, float y, float w, float h, float radius, uint rgba);
        [DllImport(Lib)] public static extern void nrl_fill_circle(IntPtr pixmap, float x, float y, float radius, uint rgba);
        [DllImport(Lib)] public static extern IntPtr nrl_font_system();
        [DllImport(Lib)] public static extern void nrl_font_free(IntPtr font);
        [DllImport(Lib)] public static extern float nrl_draw_text(IntPtr pixmap, IntPtr font, float size, float x, float y, [MarshalAs(UnmanagedType.LPUTF8Str)] string text, uint rgba);
        [DllImport(Lib)] public static extern IntPtr nrl_window_open([MarshalAs(UnmanagedType.LPUTF8Str)] string title, uint width, uint height);
        [DllImport(Lib)] public static extern void nrl_window_close(IntPtr window);
        [DllImport(Lib)] public static extern void nrl_window_present(IntPtr window, IntPtr pixmap);
        [DllImport(Lib)] public static extern int nrl_window_poll(IntPtr window, ref NrlEvent ev, int block);
        [DllImport(Lib)] public static extern IntPtr nrl_window_clipboard(IntPtr window, byte[] output, UIntPtr capacity);
        [DllImport(Lib)] public static extern void nrl_window_set_clipboard(IntPtr window, [MarshalAs(UnmanagedType.LPUTF8Str)] string text);
        [DllImport(Lib)] public static extern int nrl_window_set_transparent(IntPtr window, int on);
        [DllImport(Lib)] public static extern IntPtr nrl_window_dropped_file(IntPtr window, UIntPtr index, byte[] output, UIntPtr capacity);
    }

    public sealed class Pixmap : IDisposable
    {
        public IntPtr Handle { get; private set; }
        public Pixmap(uint width, uint height) { Handle = Native.nrl_pixmap_new(width, height); }
        public void Clear(uint rgba) => Native.nrl_pixmap_clear(Handle, rgba);
        public void Rect(float x, float y, float w, float h, uint rgba, float radius = 0) => Native.nrl_fill_rect(Handle, x, y, w, h, radius, rgba);
        public float Text(IntPtr font, float size, float x, float y, string text, uint rgba) => Native.nrl_draw_text(Handle, font, size, x, y, text, rgba);
        public bool SavePng(string path) => Native.nrl_pixmap_save_png(Handle, path) == 0;
        public void Dispose() { if (Handle != IntPtr.Zero) { Native.nrl_pixmap_free(Handle); Handle = IntPtr.Zero; } }
    }
}
