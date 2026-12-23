# sp-fidelity 0.3.8, corrigé pour Naga 30.0.2

Copie du portage non officiel de FidelityFX Super Resolution 3.1.4 en Rust et WGSL,
[sp-fidelity](https://github.com/stevepryde/sp-fidelity) de Steve Pryde, sous licence MIT
(`LICENSE.txt`, avec la notice d'AMD).

Une seule différence de code avec la version publiée : dans
`shaders/wgsl/fsr3upscaler/ffx_fsr3upscaler_upsample.wgsl`, la passe d'accumulation passe une
variable locale aux deux fonctions qui recevaient un pointeur vers un champ de structure. Naga
30.0.2 ne sait pas traduire ce pointeur en SPIR-V. Les calculs sont les mêmes. Correctif d'Adamit0.

Les sources d'origine d'AMD (`vendor/sdk-1.1.4` dans le paquet publié) ne sont pas recopiées.
Quand une version publiée contiendra la correction, ce dossier et la section `[patch.crates-io]`
de `Cargo.toml` pourront disparaître.
