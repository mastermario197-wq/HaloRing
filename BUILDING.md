# Building HALO RING

Windows 10/11, x64.

## Requirements

- [Rust](https://rustup.rs) (stable, MSVC toolchain) with the Visual Studio C++ build tools
- [.NET 10 SDK](https://dotnet.microsoft.com/download)
- [Git](https://git-scm.com)

## Everything at once

In PowerShell, in the repository folder:

```powershell
.\build_package.ps1 -Version 3.1
```

This builds the DLL and the converter, fetches and patches Reclaimer if needed, and writes the same
release as the one on Nexus Mods: `dist\HaloRing\` and `dist\HaloRing-v3.1.zip`.

## Step by step

1. The mod DLL:

   ```powershell
   cargo build --release
   ```

   Output: `target\release\halomod_rs.dll`.

2. Reclaimer, at the commit the converter is based on, with this mod's patch (clones into
   `external\Reclaimer`):

   ```powershell
   .\get_reclaimer.ps1
   ```

3. The converter, as the single self-contained exe that ships in the release:

   ```powershell
   dotnet publish converter\H2Convert -c Release -r win-x64 --self-contained true -p:PublishSingleFile=true -p:IncludeNativeLibrariesForSelfExtract=true -p:EnableCompressionInSingleFile=true -p:DebugType=none -o dist\converter_publish
   ```

   Output: `dist\converter_publish\H2Convert.exe`. (The single-file build packs the .NET runtime into
   the exe and compresses it, which is why it is about 70 MB.)
