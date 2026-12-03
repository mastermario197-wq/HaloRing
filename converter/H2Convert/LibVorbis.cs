using System;
using System.IO;
using System.Runtime.InteropServices;

namespace H2Convert;

/// <summary>Xiph's libvorbis (vorbisfile API; libvorbis.dll from vgmstream's Windows release, BSD
/// licence, next to H2Convert.exe) decoding an Ogg Vorbis stream held in memory. NVorbis turned the
/// odd packet of Reach's 4-channel weapon tails into bursts of noise where libvorbis (and MCC) give
/// silence (2026-11-06: magnum_tails_ext1 matched vgmstream at -2 dB SNR, the rest at 60-75 dB).
/// SoundsGen3 decodes with this when the DLL is there, else with NVorbis.</summary>
static class LibVorbis
{
    [StructLayout(LayoutKind.Sequential)]
    struct Callbacks { public IntPtr Read, Seek, Close, Tell; }

    [UnmanagedFunctionPointer(CallingConvention.Cdecl)] delegate UIntPtr ReadFn(IntPtr buf, UIntPtr size, UIntPtr count, IntPtr src);
    [UnmanagedFunctionPointer(CallingConvention.Cdecl)] delegate int SeekFn(IntPtr src, long offset, int whence);
    [UnmanagedFunctionPointer(CallingConvention.Cdecl)] delegate int CloseFn(IntPtr src);
    [UnmanagedFunctionPointer(CallingConvention.Cdecl)] delegate int TellFn(IntPtr src);
    // C long is 32-bit on Windows.
    [UnmanagedFunctionPointer(CallingConvention.Cdecl)] delegate int OpenCallbacksFn(IntPtr src, IntPtr vf, IntPtr initial, int ibytes, Callbacks cb);
    [UnmanagedFunctionPointer(CallingConvention.Cdecl)] delegate int ReadFloatFn(IntPtr vf, out IntPtr pcm, int samples, out int bitstream);
    [UnmanagedFunctionPointer(CallingConvention.Cdecl)] delegate int ClearFn(IntPtr vf);

    static OpenCallbacksFn open;
    static ReadFloatFn readFloat;
    static ClearFn clear;
    static bool tried;

    /// <summary>True when libvorbis.dll loaded (next to the exe, or the current folder).</summary>
    public static bool Available
    {
        get
        {
            if (tried) return open != null;
            tried = true;
            var dir = Path.GetDirectoryName(Environment.ProcessPath) ?? AppContext.BaseDirectory;
            foreach (var path in new[] { Path.Combine(dir, "libvorbis.dll"), Path.Combine(AppContext.BaseDirectory, "libvorbis.dll") })
            {
                if (!File.Exists(path) || !NativeLibrary.TryLoad(path, out var h)) continue;
                try
                {
                    open = Marshal.GetDelegateForFunctionPointer<OpenCallbacksFn>(NativeLibrary.GetExport(h, "ov_open_callbacks"));
                    readFloat = Marshal.GetDelegateForFunctionPointer<ReadFloatFn>(NativeLibrary.GetExport(h, "ov_read_float"));
                    clear = Marshal.GetDelegateForFunctionPointer<ClearFn>(NativeLibrary.GetExport(h, "ov_clear"));
                    Console.WriteLine($"libvorbis: {path}");
                    return true;
                }
                catch (Exception e) { Console.WriteLine($"libvorbis: {path}: {e.Message}"); open = null; }
            }
            Console.WriteLine("libvorbis: libvorbis.dll not found, decoding with NVorbis");
            return false;
        }
    }

    /// <summary>All of an Ogg Vorbis stream as interleaved floats (`channels` per frame). The whole
    /// stream goes in as vorbisfile's "initial" bytes, not seekable; the read callback only reports
    /// the end (with seek/tell callbacks ov_open_callbacks answered OV_ENOTVORBIS on valid streams).</summary>
    public static float[] Decode(byte[] ogg, int channels)
    {
        ReadFn read = (_, _, _, _) => UIntPtr.Zero;
        var cb = new Callbacks { Read = Marshal.GetFunctionPointerForDelegate(read) };
        var vf = Marshal.AllocHGlobal(8192);
        var pin = GCHandle.Alloc(ogg, GCHandleType.Pinned);
        try
        {
            unsafe { new Span<byte>((void*)vf, 8192).Clear(); }
            int r = open(IntPtr.Zero, vf, pin.AddrOfPinnedObject(), ogg.Length, cb);
            if (r != 0) throw new InvalidDataException($"ov_open_callbacks failed ({r})");
            var outp = new float[0];
            var list = new System.Collections.Generic.List<float>(ogg.Length * 4);
            var tmp = new float[4096];
            try
            {
                int n;
                while ((n = readFloat(vf, out var pcm, 4096, out _)) > 0)
                {
                    int start = list.Count;
                    for (int i = 0; i < n * channels; i++) list.Add(0);
                    for (int c = 0; c < channels; c++)
                    {
                        Marshal.Copy(Marshal.ReadIntPtr(pcm, c * IntPtr.Size), tmp, 0, n);
                        for (int i = 0; i < n; i++) list[start + i * channels + c] = tmp[i];
                    }
                }
                if (n < 0) Console.WriteLine($"  libvorbis: read error {n}");
            }
            finally { clear(vf); }
            return list.ToArray();
        }
        finally
        {
            pin.Free();
            Marshal.FreeHGlobal(vf);
            GC.KeepAlive(read);
        }
    }
}
