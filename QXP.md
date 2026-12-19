# Qxp

Fork de [Arke](https://github.com/Koimsurai/Arke) (AGPL-3.0, © Koimsurai), modificado desde 2026-12.

- Cambios nuestros: nombre, logo, identificadores propios (conviven con Arke), clave y releases propias.
- `qxp-sync` fusiona cada release estable de Arke, la prueba y publica; si falla abre un issue.
- A mano: `git fetch upstream tag vX.Y.Z && git merge vX.Y.Z`, `git tag v$(bash tools/qxp/next-version.sh X.Y.Z)`, push.
- Para separarse de Arke: desactivar `qxp-sync`.
- Clave de firma: `%USERPROFILE%\.qxp\update.key` (guarda copia; sin ella no hay actualizaciones).
