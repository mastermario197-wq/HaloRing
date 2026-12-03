using System.IO;
using System.Runtime.InteropServices;

namespace H2Convert;

/// <summary>
/// Decodes WMA v2 audio (Halo 2's music: MCC keeps the Vista version's WMA in sounds_*.dat) to 16-bit
/// PCM with Windows' own WMA decoder (Media Foundation's CWMADecMediaObject), so the converter needs
/// no codec of its own and players need nothing but Windows.
///
/// A music chunk is a DirectShow AM_MEDIA_TYPE (audio / WMA v2 / FORMAT_WaveFormatEx) whose
/// WAVEFORMATEX (cbFormat bytes at 0x40) is followed by the packets, nBlockAlign bytes each.
/// </summary>
internal static unsafe class WmaDecoder
{
    const int HeaderFormatSize = 0x3C, HeaderFormat = 0x40;
    const ushort WaveFormatWma2 = 0x161;

    /// True when the chunk starts with an audio media type holding a WMA v2 format.
    public static bool Looks(byte[] chunk) =>
        chunk.Length > HeaderFormat + 18 && chunk[0] == (byte)'a' && chunk[1] == (byte)'u' && chunk[2] == (byte)'d' && chunk[3] == (byte)'s'
        && BitConverter.ToUInt16(chunk, HeaderFormat) == WaveFormatWma2;

    /// <summary>One chunk to interleaved 16-bit PCM.</summary>
    public static short[] Decode(byte[] chunk, out int channels, out int rate)
    {
        int cbFormat = BitConverter.ToInt32(chunk, HeaderFormatSize);
        channels = BitConverter.ToUInt16(chunk, HeaderFormat + 2);
        rate = BitConverter.ToInt32(chunk, HeaderFormat + 4);
        int blockAlign = BitConverter.ToUInt16(chunk, HeaderFormat + 12);
        int dataStart = HeaderFormat + cbFormat;
        if (blockAlign <= 0 || dataStart >= chunk.Length) throw new InvalidDataException("WMA chunk: bad format");

        Check(CoInitializeEx(IntPtr.Zero, 0), allowChanged: true);
        Check(MFStartup(0x00020070, 0));
        IntPtr mft = IntPtr.Zero, inType = IntPtr.Zero, outType = IntPtr.Zero;
        var pcm = new List<short>(chunk.Length * 8);
        try
        {
            var clsid = new Guid("2eeb4adf-4578-4d10-bca7-bb955f56320a"); // CLSID_CWMADecMediaObject
            var iid = new Guid("bf94c121-5b05-4e6f-8000-ba598961414d");   // IID_IMFTransform
            Check(CoCreateInstance(ref clsid, IntPtr.Zero, 1, ref iid, out mft));

            Check(MFCreateMediaType(out inType));
            fixed (byte* wfx = &chunk[HeaderFormat]) Check(MFInitMediaTypeFromWaveFormatEx(inType, wfx, (uint)cbFormat));
            Check(Vt<SetType>(mft, 15)(mft, 0, inType, 0));

            var outFmt = new byte[18];
            BitConverter.TryWriteBytes(outFmt.AsSpan(0), (ushort)1);
            BitConverter.TryWriteBytes(outFmt.AsSpan(2), (ushort)channels);
            BitConverter.TryWriteBytes(outFmt.AsSpan(4), rate);
            BitConverter.TryWriteBytes(outFmt.AsSpan(8), rate * channels * 2);
            BitConverter.TryWriteBytes(outFmt.AsSpan(12), (ushort)(channels * 2));
            BitConverter.TryWriteBytes(outFmt.AsSpan(14), (ushort)16);
            Check(MFCreateMediaType(out outType));
            fixed (byte* wfx = outFmt) Check(MFInitMediaTypeFromWaveFormatEx(outType, wfx, 18));
            Check(Vt<SetType>(mft, 16)(mft, 0, outType, 0));

            Vt<Message>(mft, 23)(mft, 0x10000000, IntPtr.Zero); // NOTIFY_BEGIN_STREAMING
            Vt<Message>(mft, 23)(mft, 0x10000003, IntPtr.Zero); // NOTIFY_START_OF_STREAM

            long time = 0;
            for (int at = dataStart; at + blockAlign <= chunk.Length; at += blockAlign)
            {
                IntPtr sample = MakeSample(chunk, at, blockAlign);
                Vt<SetTime>(sample, 36)(sample, time);
                time += 10_000;
                int hr = Vt<Input>(mft, 24)(mft, 0, sample, 0);
                if (hr == MF_E_NOTACCEPTING)
                {
                    Drain(mft, pcm, channels);
                    hr = Vt<Input>(mft, 24)(mft, 0, sample, 0);
                }
                Marshal.Release(sample);
                Check(hr);
                Drain(mft, pcm, channels);
            }
            Vt<Message>(mft, 23)(mft, 0x00000001, IntPtr.Zero); // COMMAND_DRAIN
            Drain(mft, pcm, channels);
        }
        finally
        {
            if (inType != IntPtr.Zero) Marshal.Release(inType);
            if (outType != IntPtr.Zero) Marshal.Release(outType);
            if (mft != IntPtr.Zero) Marshal.Release(mft);
        }
        return pcm.ToArray();
    }

    const int MF_E_NOTACCEPTING = unchecked((int)0xC00D36B5);
    const int MF_E_TRANSFORM_NEED_MORE_INPUT = unchecked((int)0xC00D6D72);
    const int MF_E_TRANSFORM_STREAM_CHANGE = unchecked((int)0xC00D6D61);

    [StructLayout(LayoutKind.Sequential)]
    struct OutputDataBuffer
    {
        public uint StreamId;
        public IntPtr Sample;
        public uint Status;
        public IntPtr Events;
    }

    [StructLayout(LayoutKind.Sequential)]
    struct OutputStreamInfo
    {
        public uint Flags;
        public uint Size;
        public uint Alignment;
    }

    /// Pulls every decoded block the decoder has ready.
    static void Drain(IntPtr mft, List<short> pcm, int channels)
    {
        OutputStreamInfo info;
        Check(Vt<StreamInfo>(mft, 7)(mft, 0, &info));
        bool providesSamples = (info.Flags & 0x100) != 0;
        int size = (int)Math.Max(info.Size, 65536);
        for (int guard = 0; guard < 10_000; guard++)
        {
            var buf = new OutputDataBuffer { StreamId = 0, Sample = providesSamples ? IntPtr.Zero : MakeSample(null, 0, size) };
            uint status;
            int hr = Vt<Output>(mft, 25)(mft, 0, 1, &buf, &status);
            if (buf.Events != IntPtr.Zero) Marshal.Release(buf.Events);
            if (hr == MF_E_TRANSFORM_NEED_MORE_INPUT)
            {
                if (buf.Sample != IntPtr.Zero) Marshal.Release(buf.Sample);
                return;
            }
            if (hr == MF_E_TRANSFORM_STREAM_CHANGE)
            {
                if (buf.Sample != IntPtr.Zero) Marshal.Release(buf.Sample);
                throw new InvalidDataException("WMA decoder changed its output format");
            }
            try
            {
                Check(hr);
                Check(Vt<Contiguous>(buf.Sample, 41)(buf.Sample, out IntPtr mb));
                byte* p;
                uint max, cur;
                Check(Vt<Lock>(mb, 3)(mb, &p, &max, &cur));
                var s = new ReadOnlySpan<short>(p, (int)cur / 2);
                foreach (var v in s) pcm.Add(v);
                Vt<Unlock>(mb, 4)(mb);
                Marshal.Release(mb);
            }
            finally
            {
                if (buf.Sample != IntPtr.Zero) Marshal.Release(buf.Sample);
            }
        }
    }

    /// An IMFSample with one memory buffer of `size` bytes (filled from `src` at `at` when given).
    static IntPtr MakeSample(byte[] src, int at, int size)
    {
        Check(MFCreateMemoryBuffer((uint)size, out IntPtr mb));
        if (src != null)
        {
            byte* p;
            uint max, cur;
            Check(Vt<Lock>(mb, 3)(mb, &p, &max, &cur));
            Marshal.Copy(src, at, (IntPtr)p, size);
            Vt<Unlock>(mb, 4)(mb);
            Check(Vt<SetLength>(mb, 6)(mb, (uint)size));
        }
        Check(MFCreateSample(out IntPtr sample));
        Check(Vt<AddBuffer>(sample, 42)(sample, mb));
        Marshal.Release(mb);
        return sample;
    }

    static void Check(int hr, bool allowChanged = false)
    {
        if (hr >= 0) return;
        if (allowChanged && hr == unchecked((int)0x80010106)) return; // RPC_E_CHANGED_MODE
        Marshal.ThrowExceptionForHR(hr);
    }

    /// A COM method by vtable slot (IUnknown is 0-2; IMFTransform: 7 GetOutputStreamInfo, 15/16
    /// Set{Input,Output}Type, 23 ProcessMessage, 24 ProcessInput, 25 ProcessOutput; IMFSample (after
    /// IMFAttributes' 30): 36 SetSampleTime, 41 ConvertToContiguousBuffer, 42 AddBuffer; IMFMediaBuffer:
    /// 3 Lock, 4 Unlock, 6 SetCurrentLength).
    static T Vt<T>(IntPtr obj, int slot) where T : Delegate =>
        Marshal.GetDelegateForFunctionPointer<T>(Marshal.ReadIntPtr(Marshal.ReadIntPtr(obj), slot * IntPtr.Size));

    [UnmanagedFunctionPointer(CallingConvention.StdCall)] delegate int SetType(IntPtr self, uint stream, IntPtr type, uint flags);
    [UnmanagedFunctionPointer(CallingConvention.StdCall)] delegate int Message(IntPtr self, uint msg, IntPtr param);
    [UnmanagedFunctionPointer(CallingConvention.StdCall)] delegate int Input(IntPtr self, uint stream, IntPtr sample, uint flags);
    [UnmanagedFunctionPointer(CallingConvention.StdCall)] delegate int Output(IntPtr self, uint flags, uint count, OutputDataBuffer* buffers, uint* status);
    [UnmanagedFunctionPointer(CallingConvention.StdCall)] delegate int StreamInfo(IntPtr self, uint stream, OutputStreamInfo* info);
    [UnmanagedFunctionPointer(CallingConvention.StdCall)] delegate int SetTime(IntPtr self, long time);
    [UnmanagedFunctionPointer(CallingConvention.StdCall)] delegate int Contiguous(IntPtr self, out IntPtr buffer);
    [UnmanagedFunctionPointer(CallingConvention.StdCall)] delegate int AddBuffer(IntPtr self, IntPtr buffer);
    [UnmanagedFunctionPointer(CallingConvention.StdCall)] delegate int Lock(IntPtr self, byte** data, uint* max, uint* cur);
    [UnmanagedFunctionPointer(CallingConvention.StdCall)] delegate int Unlock(IntPtr self);
    [UnmanagedFunctionPointer(CallingConvention.StdCall)] delegate int SetLength(IntPtr self, uint length);

    [DllImport("ole32.dll")] static extern int CoInitializeEx(IntPtr reserved, uint coinit);
    [DllImport("ole32.dll")] static extern int CoCreateInstance(ref Guid clsid, IntPtr outer, uint context, ref Guid iid, out IntPtr obj);
    [DllImport("mfplat.dll")] static extern int MFStartup(uint version, uint flags);
    [DllImport("mfplat.dll")] static extern int MFCreateMediaType(out IntPtr type);
    [DllImport("mfplat.dll")] static extern int MFInitMediaTypeFromWaveFormatEx(IntPtr type, byte* wfx, uint size);
    [DllImport("mfplat.dll")] static extern int MFCreateSample(out IntPtr sample);
    [DllImport("mfplat.dll")] static extern int MFCreateMemoryBuffer(uint size, out IntPtr buffer);
}
