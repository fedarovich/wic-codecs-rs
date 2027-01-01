# The ARM64X forwarder

On Windows on ARM a 64-bit process is either ARM64 or emulated x64, and both read the same view of the registry, so
both find the same `InprocServer32` path. A DLL built by Rust holds code for one of the two only.

The DLL registered there is therefore an ARM64X DLL without code. Loaded into an ARM64 process it forwards its four
exports to `WicCodecsRs_arm64.dll`; loaded into an x64 process it forwards them to `WicCodecsRs_x64.dll`. Both lie
next to it. 32-bit processes read another view of the registry, which names the x86 DLL.

`cargo xtask forwarder` builds it, following
<https://learn.microsoft.com/windows/arm/arm64x-build#building-an-arm64x-pure-forwarder-dll>. It needs the Visual
Studio components "MSVC ARM64/ARM64EC build tools" (`Microsoft.VisualStudio.Component.VC.Tools.ARM64` and
`Microsoft.VisualStudio.Component.VC.Tools.ARM64EC`) and a Windows SDK with the ARM64 libraries.
