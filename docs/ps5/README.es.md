# FasterMP en PS5

*[English](README.md) | Español | [Português (Brasil)](README.pt.md)*

Una PS5 con jailbreak puede entrar en los mismos servidores de FasterMP que los jugadores de PC. Envías **un solo archivo**, `sixm-bridge-ps5.elf`. Lleva dentro la parte del juego (Leonida Duo) y la instala él mismo. **No necesitas buscar ni enviar un payload de Leonida Duo aparte.**

## Qué necesitas

- Una PS5 con jailbreak, con un cargador de ELF escuchando en el puerto 9021 y ps5debug-NG cargado. El firmware que sirve depende de tu jailbreak; el repositorio no da una lista de versiones, así que pregunta en el canal de ayuda de PS5 en [Fluxer](https://fluxer.gg/5G405E0X).
- Tu propia copia del juego, versión PPSA38500 01.002.001 exacta.
- Un enviador de payloads (cualquier herramienta que envíe un archivo al puerto 9021).
- Ningún otro menú de mods de GTA cargado. La parte del juego no se instala si hay uno.
- Una forma de poner un archivo de texto en la carpeta `/data` de la consola (por ejemplo, FTP).

## Consigue el archivo

1. Abre la [última versión](https://github.com/traidy2222/FasterMP/releases/latest).
2. Descarga `sixm-bridge-ps5.elf` y `sixm-bridge-ps5.elf.sha256`.
3. Comprueba el archivo con el `.sha256`.

Las versiones de prueba de un pull request salen de CI: el artefacto `sixm-bridge-ps5` del workflow `ps5`, que se guarda 7 días. Usa la versión publicada, salvo que te pidan probar otra.

## Envíalo

1. Crea `/data/sixm-bridge/args.txt` en la consola, un ajuste por línea (`#` empieza un comentario):
   ```
   # el servidor: dirección[:puerto]
   203.0.113.5:30120
   # la huella del certificado del servidor (sale en la lista de servidores)
   --fp
   0123abcd...64 caracteres hex...
   --name
   PS5 Player
   --key
   ps5.key
   ```
2. Inicia el juego y entra al mundo.
3. Envía `sixm-bridge-ps5.elf` al puerto 9021 con tu enviador de payloads.
4. Espera unos segundos. El puente instala la parte del juego y entra al servidor. Si lo enviaste antes de que el juego estuviera listo, lo reintenta cada 30 segundos.

Lo envías una vez. Cuando un servidor pasa a una versión más nueva, el puente se actualiza solo.

## Elegir y entrar a un servidor

El servidor y tu nombre salen de `args.txt`. El buscador de servidores es una página web: desde un móvil en la misma red abre `http://<IP-de-la-PS5>:30182/?t=<token>`. El token está en `/data/sixm-bridge/bridge.log`. Tu nombre siempre termina en ` [PS5]`.

Prueba primero en tu propio servidor. No uses dos puentes con la misma clave: se expulsan entre sí.

## Qué funciona y qué todavía no

- Funciona: caminar, conducir, otros jugadores y su ropa, chat con el teclado de la PS5 (L1 + Derecha; Círculo lo cierra), los paneles y avisos de los scripts del servidor, menús web mostrados como listas para el mando.
- Voz: solo si `--ps5-voice` está en `args.txt`. Mantén pulsado el panel táctil para hablar.
- Todavía no: golpear a jugadores de PC, agacharse y el buscador de servidores en la tele (usa la página del móvil).
- Aún sin probar en consola: los menús web.

## Errores comunes

Lee `/data/sixm-bridge/bridge.log` (por FTP). También `/data/leonida_loader.log`.

| Ves | Qué significa |
|---|---|
| `unknown option ... one item per line` | Una opción y su valor están en la misma línea de `args.txt`. Pon cada uno en su propia línea, como arriba. |
| `game side: installed` | Funcionó. |
| `game side: GTA isn't running yet; sending it again in 30 s` | Entra al mundo. Lo reintenta solo. |
| `game side: no answer ... is ps5debug-NG loaded?` | Carga ps5debug-NG y envía el archivo otra vez. |
| `game side: the ELF loader ... didn't take it` | El cargador del puerto 9021 no acepta el archivo. Revísalo o envía el archivo a mano. |
| `watchdog: main loop stuck` | El puente deja de avanzar. A los 60 segundos se cierra solo. El repositorio no tiene arreglo para esto: manda `bridge.log` al canal de ayuda de PS5. |

## Cómo reportar un fallo

1. Cuenta qué hiciste, qué esperabas y qué pasó. Añade la versión del juego y qué enviador de payloads usas.
2. Adjunta `bridge.log` (y `/data/leonida_loader.log` si falló la parte del juego).
3. Quita antes tu dirección IP, nombres y claves del texto.
4. Publícalo en el canal de bug-reports de Fluxer, o abre un [issue en GitHub](https://github.com/traidy2222/FasterMP/issues).

Más detalle (en inglés): [README del puente](../../apps/ps5-bridge/README.md).
