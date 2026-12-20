# Qxp

Fork de [Arke](https://github.com/Koimsurai/Arke) (AGPL-3.0, © Koimsurai), modificado desde 2026-12.

- Cambios nuestros: nombre, logo, identificadores propios (conviven con Arke), clave y releases propias.
- `qxp-sync` fusiona cada release estable de Arke, la prueba y publica; si falla abre un issue.
- A mano: `git fetch upstream tag vX.Y.Z && git merge vX.Y.Z`, `git tag v$(bash tools/qxp/next-version.sh X.Y.Z)`, push.
- Para separarse de Arke: desactivar `qxp-sync`.
- Clave de firma: `%USERPROFILE%\.qxp\update.key` (guarda copia; sin ella no hay actualizaciones).

## Plan

### Hecho
- [x] Fork con nombre, logo, identidad y clave propias; convive con Arke.
- [x] Sincronización diaria con las releases de Arke y releases firmadas (v0.14.101).
- [x] Editor de texto en pestaña: se abre al abrir el archivo (o con F4), Ctrl+S, borradores.
- [x] Los comprimidos (zip, 7z, rar, tar…) se abren siempre como carpeta.
- [x] Logo A (pestaña de carpeta).

### Por hacer
- [ ] Editor: ajuste de línea, barra de desplazamiento, ANSI, botón para descartar un borrador, textos traducibles.
- [ ] Vista previa de Markdown.
- [ ] PDF en pestaña.
- [ ] Funciones de qlk (visor), reescritas en GPUI.
- [ ] Abrir con Qxp desde fuera: asociar .txt/.md/.zip en Windows.
- [ ] Probar una actualización automática de una release a la siguiente.
