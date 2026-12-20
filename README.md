<p align="center"><img src="crates/app/assets/brand/arke.svg" width="96" alt="Qxp"></p>

# Qxp

Un explorador de archivos para Windows hecho en Rust. Lo empecé porque quería que mi explorador abriese y editase los archivos él mismo, sin depender de otras apps.

Es un fork de [Arke](https://github.com/Koimsurai/Arke), de Koimsurai: casi todo lo que hace viene de ahí, y sus versiones nuevas se fusionan solas cada día.

Está en desarrollo: funciona, pero lo añadido por mí es reciente y hay cosas a medias.

## Qué añade a Arke

- **Editor de texto en pestaña.** Los txt, md y similares se abren dentro del explorador. `Ctrl+S` guarda y los cambios sin guardar quedan como borrador. Hasta 2 MB, en UTF-8 o UTF-16.
- **Comprimidos como carpetas.** zip, 7z, rar, tar… se abren siempre como una carpeta, sin preguntar con qué.
- **Nombre, icono e identidad propios**, así que convive con Arke instalado.

## Qué tiene de Arke

Pestañas verticales y espacios de trabajo, vista dividida, búsqueda instantánea por nombre, vista previa, operaciones de archivo en segundo plano y sin telemetría ni cuentas. La lista completa está en el [README de Arke](https://github.com/Koimsurai/Arke#readme).

## Instalar

Descarga el `.exe` de [Releases](../../releases/latest) y ejecútalo. No está firmado, así que Windows mostrará "Windows protegió tu PC": pulsa *Más información* y luego *Ejecutar de todas formas*.

## Compilar

Hace falta [Rust](https://rustup.rs).

```
cargo run --release -p arke-app --bin arke
cargo nextest run --workspace
```

## Pendiente

Vista previa de Markdown, PDF en pestaña, usar Qxp como ventana "Abrir" de los navegadores y las funciones de mi visor qlk. El detalle está en [QXP.md](QXP.md).

## Licencia

[AGPL-3.0](LICENSE). Arke es © Koimsurai; los cambios de este fork se publican bajo la misma licencia.
