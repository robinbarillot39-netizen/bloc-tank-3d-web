# BLOC TANK 3D — Interface Web & Moteur WASM (GitHub Pages)

Dépôt **public** contenant l'interface WebGL 3D (`voxel-tank.html`) et le moteur de terrain/physique compilé en **Rust WebAssembly** (`engine-wasm/`), publié automatiquement sur **GitHub Pages**.

- **Jouer en ligne** : https://robinbarillot39-netizen.github.io/bloc-tank-3d-web/
- **Serveur Rust (dépôt privé)** : `bloc-tank-3d-server`

## Connexion au serveur Cloudflare Quick Tunnel

Aucune adresse IP personnelle ni aucun secret n'est présent dans ce dépôt public :
1. **Option 1 (Secret GitHub Actions)** : dans **Settings → Secrets and variables → Actions**, ajoutez le secret `BACKEND_URL` contenant l'URL `https://xxxx.trycloudflare.com` de votre serveur, puis relancez le workflow **Deploy to GitHub Pages**.
2. **Option 2 (Dans le jeu)** : ouvrez le menu **👤 Compte → Serveur en ligne (Cloudflare Tunnel)** et collez votre URL `https://xxxx.trycloudflare.com`.
3. **Option 3 (Lien de partage direct)** : envoyez à vos amis `https://robinbarillot39-netizen.github.io/bloc-tank-3d-web/?server=https://xxxx.trycloudflare.com` pour les connecter automatiquement en 1 clic.

## Sécurité CI

Chaque push et pull request est automatiquement analysé par :
- **Gitleaks** (détection de fuites de secrets/tokens)
- **CodeQL** (analyse statique JavaScript & Rust WASM)
