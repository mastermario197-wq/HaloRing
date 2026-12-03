Changes this mod makes to Reclaimer (GPL-3.0, https://github.com/Gravemind2401/Reclaimer).
Base: upstream commit 36224d7 ("fix build error in newer dotnet build tools", 2026-09-20).
get_reclaimer.ps1 (repo root) does this for you. By hand:
  git clone https://github.com/Gravemind2401/Reclaimer.git external/Reclaimer
  git -C external/Reclaimer checkout 36224d7
  git -C external/Reclaimer apply ../../converter/reclaimer_patch/reclaimer_halomod.patch
