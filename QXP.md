# Qxp

Fork de [Arke](https://github.com/Koimsurai/Arke) (AGPL-3.0, © Koimsurai), modificado desde 2026-12.

- Cambios nuestros: nombre, logo, identificadores propios (conviven con Arke), clave y releases propias.
- `qxp-sync` fusiona cada release estable de Arke, la prueba y publica; si falla abre un issue.
- Cada push a `main` publica la versión siguiente (`qxp-release`): el Qxp instalado se actualiza solo (al arrancar y cada hora).
- A mano: `git fetch upstream tag vX.Y.Z && git merge vX.Y.Z`, `git tag v$(bash tools/qxp/next-version.sh X.Y.Z)`, push.
- Para separarse de Arke: desactivar `qxp-sync`.
- Clave de firma: `%USERPROFILE%\.qxp\update.key` (guarda copia; sin ella no hay actualizaciones).

- Todo texto visible va en `crates/app/locales/qxp.yml`, en los 15 idiomas de Arke (lo comprueba `source_checks`).

## Plan

### Hecho
- [x] Fork con nombre, logo, identidad y clave propias; convive con Arke.
- [x] Sincronización diaria con las releases de Arke y releases firmadas (v0.14.101).
- [x] Editor de texto en pestaña: se abre al abrir el archivo (o con F4), Ctrl+S, borradores.
- [x] Los scripts (py, js, ps1, bat) se ejecutan con doble clic; "Editar" en su menú contextual (ocultable y movible como las demás entradas).
- [x] Los comprimidos (zip, 7z, rar, tar…) se abren siempre como carpeta.
- [x] Logo A (pestaña de carpeta).
- [x] Configuración › Documentos: editor sí/no, al cerrar (preguntar, guardar solo, nada), tamaño de texto, números de línea.
- [x] Editor de código: colores según el énfasis (syntect), pares, sangría, Ctrl+F, Ctrl+/, ANSI.

### Por hacer
- [ ] Editor: ajuste de línea, barra de desplazamiento, reemplazar, botón para descartar un borrador.
- [ ] Vista previa de Markdown.
- [ ] PDF en pestaña.
- [ ] Qxp como diálogo "Abrir" de navegadores y apps.
- [ ] Funciones de qlk (visor), reescritas en GPUI.
- [ ] Abrir con Qxp desde fuera: asociar .txt/.md/.zip en Windows.
- [ ] Probar una actualización automática de una release a la siguiente.
- [ ] Comparar dos archivos (idea): "Comparar con…" entre dos archivos abiertos (pestañas o panel dividido) o elegidos en la carpeta: lado a lado, líneas cambiadas en color y desplazamiento sincronizado. Casos: un config y su copia, dos versiones de un documento, el archivo de dentro de un zip frente al de fuera. En imágenes, deslizador antes/después.
