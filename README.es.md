<p align="center">
  <img src="assets/muselink-logo.png" alt="Icono de la aplicación MuseLink" width="128">
</p>

<h1 align="center">MuseLink — Amplificador de capacidades de Muse en tus computadoras</h1>

<p align="center">
  MuseLink amplía lo que Muse puede hacer en tus propias computadoras con Windows, Linux y macOS. Muse puede asignar tareas a los agentes de programación locales que ya tienes en tu equipo (Claude Code, Codex, Antigravity, Cursor y más) —tú las apruebas, ellos trabajan en worktrees de Git aislados y los resultados regresan con evidencia objetiva de Git para su revisión—, leer y escribir archivos dentro de las carpetas que autorices y ejecutar comandos reales dentro de un entorno aislado (sandbox) con escritura restringida en varios dispositivos. Se conecta a través del conector personalizado oficial de Muse y de un puente MCP local que solo escucha en la interfaz de bucle local (loopback), sin almacenar nunca tu cuenta de Muse, tu contraseña ni tu sesión de inicio, y nunca simula inicios de sesión ni llama a API no oficiales.
</p>

<p align="center">
  <a href="README.md">简体中文</a> · <a href="README.en.md">English</a> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <strong>Español</strong>
  <br>
  <a href="https://github.com/Aenvo/MuseLink/releases/latest">Descargar la última versión</a> ·
  <a href="#inicio-rápido">Inicio rápido</a> · <a href="#preguntas-frecuentes">Preguntas frecuentes</a> · <a href="#compilar-desde-el-código-fuente">Compilar desde el código fuente</a> ·
  <a href="CHANGELOG.en.md">Registro de cambios</a>
</p>

<p align="center">
  <img alt="Windows x64" src="https://img.shields.io/badge/Windows-x64-0078D4">
  <img alt="Linux x64" src="https://img.shields.io/badge/Linux-x64-FCC624?logo=linux&amp;logoColor=black">
  <img alt="macOS Universal" src="https://img.shields.io/badge/macOS-Universal-181717?logo=apple&amp;logoColor=white">
  <img alt="Tauri 2" src="https://img.shields.io/badge/Tauri-2-24C8DB?logo=tauri&amp;logoColor=white">
  <a href="./LICENSE"><img alt="Licencia MIT" src="https://img.shields.io/badge/License-MIT-green"></a>
  <br>
  <a href="https://github.com/Aenvo/MuseLink/releases/latest"><img alt="Última versión" src="https://img.shields.io/github/v/release/Aenvo/MuseLink"></a>
  <a href="https://github.com/Aenvo/MuseLink/stargazers"><img alt="Estrellas en GitHub" src="https://img.shields.io/github/stars/Aenvo/MuseLink"></a>
  <a href="https://github.com/Aenvo/MuseLink/releases"><img alt="Descargas" src="https://img.shields.io/github/downloads/Aenvo/MuseLink/total"></a>
</p>

![Banner de MuseLink: Muse, ampliado. Tu cuenta, intacta. Interfaz y documentación en chino simplificado, inglés, japonés y coreano, para Windows, macOS y Linux](assets/muselink-banner.jpg)

![Vista general de MuseLink que muestra los contadores de colaboración con agentes locales, el estado de la conexión, el punto de conexión y la actividad de archivos](assets/readme/en/overview.png)

## Límites de seguridad

MuseLink amplía el alcance de Muse sin poner tu cuenta en juego: todo pasa por el canal oficial del conector y nada se ejecuta hasta que tú lo apruebas.

- **Tu cuenta queda fuera**: MuseLink se conecta a través del conector personalizado oficial de Muse. Nunca almacena tu cuenta de Muse, tu contraseña ni tu sesión de inicio, nunca simula inicios de sesión y nunca llama a API no oficiales.
- **Sin servidor intermediario**: se ejecuta por completo en tu propia computadora, sin relé ni telemetría operados por el autor. El tráfico de tus archivos y comandos viaja solo por el canal cifrado de Tailscale o Cloudflare que elijas, entre tu computadora y Muse, y el MCP de los agentes locales se enlaza estrictamente a `127.0.0.1`.
- **Permisos acotados**: cada Muse recibe su propio token dedicado (en disco solo se guarda su hash), limitado a las carpetas y capacidades que elijas. La ejecución de comandos está desactivada por defecto; una vez activada, se ejecuta en un sandbox con escritura restringida, las acciones de alto riesgo necesitan tu confirmación y las concesiones de aprobación automática temporizadas viven solo en memoria y vencen por sí solas.
- **Código abierto y verificable**: con licencia MIT, cada límite anterior puede comprobarse contra el código fuente. Consulta [Límites de acceso y conexión](#límites-de-acceso-y-conexión) para el detalle técnico y las [preguntas frecuentes](#preguntas-frecuentes) para las dudas habituales.

## Aspectos destacados

- **Colaboración con agentes locales (beta)**: Muse asigna tareas estructuradas, a través de una bandeja de entrada local controlada y de un MCP que solo escucha en loopback, a los agentes de programación que ya tienes en tu equipo (Claude Code, Codex, Antigravity, Cursor y más). Los agentes de escritorio o de IDE reclaman las tareas (o se lanzan mediante la CLI local con un clic) y las ejecutan dentro de worktrees de Git aislados, con un lienzo interactivo de dependencias en forma de DAG, corte en cascada ante fallos, revisión del plan y respuestas de aclaración, traspaso entre agentes a mitad de tarea y entregas bidireccionales de imágenes y archivos de hasta 10 MiB. Los resultados regresan con diffs objetivos y evidencia de Git para su revisión, y los traspasos inversos permanecen estrictamente invisibles para Muse hasta que tú los apruebas. La identidad del trabajador es autodeclarada y no verificada, de modo que las revisiones se apoyan en la evidencia de Git recopilada de forma independiente.

- **Acceso remoto desde cualquier lugar, a elegir según la exposición**: no necesitas una IP pública estática ni redirección de puertos en el router: hay tres puntos de conexión HTTPS cifrados: Tailscale Funnel (por defecto; alcanzable públicamente y autenticado con token), Tailscale Serve (solo dentro de la Tailnet; el punto de conexión nunca sale de tu tailnet) o un túnel con nombre de Cloudflare en tu propio dominio (alcanzable públicamente y autenticado con token). Si no quieres que el punto de conexión quede expuesto a la internet pública, elige Serve. Los dos modos de Tailscale nunca se cruzan por accidente: el modo Serve se niega a tomar un Funnel público activo y el modo Funnel se niega a convertir automáticamente una asignación Serve existente en pública.
- **Orquestación de varios dispositivos**: despliega MuseLink al mismo tiempo en tu computadora de casa, tu portátil del trabajo, tu Mac y tus equipos Linux. Cada computadora recibe su propio nombre de dispositivo y su propio conector, de modo que puedes dirigirte a un dispositivo concreto por su nombre sin confusiones entre dispositivos, con confirmación sincronizada de los cambios de nombre.
- **Tokens para varios Muse y alcance por árbol de carpetas**: emite tokens separados para varios Muse en un mismo equipo (en disco se guardan solo como hashes SHA-256), acota por token las operaciones y los árboles de carpetas y subcarpetas autorizadas, actívalos, rótalos o revócalos de forma individual, sincroniza automáticamente los nombres de Muse y verifica la identidad de quien llama con notas de Muse inmutables para la IA en los registros y en las aprobaciones.
- **Acceso a archivos acotado y transferencia rápida**: autoriza carpetas seleccionadas o unidades fijas locales con protección integrada de credenciales y de rutas del sistema, verificación mediante descriptores del sistema operativo contra escapes de ruta, búsqueda indexada rápida, lectura de archivos grandes por fragmentos y transmisión binaria en bruto.
- **Comandos en sandbox, aprobación remota entre dispositivos y aislamiento fuera de banda (Windows / Linux / macOS)**: desactivado por defecto; cuando se activa, Muse ejecuta comandos del proyecto dentro de un sandbox con escritura restringida (SID por espacio de trabajo en Windows; `bubblewrap` con reserva automática al LSM Landlock del kernel en Linux; Seatbelt / `sandbox-exec` integrados en macOS) y puedes activar opcionalmente una consola de aprobación remota fuera de banda (`/approval`, que devuelve 404 por defecto) desde otra computadora o desde el navegador del teléfono, con un PIN independiente de alto riesgo, aprobación automática temporizada por niveles y solo en memoria, y desactivación de emergencia de tokens de nivel L1: los tokens de Muse y las sesiones de aprobación están estrictamente aislados, de modo que ni siquiera una IA sometida a inyección de prompts puede aprobarse a sí misma ni ampliar las carpetas autorizadas.
- **Experiencia nativa en 4 idiomas (简体中文 · English · 日本語 · 한국어)**: la aplicación de escritorio, la consola de aprobación remota entre dispositivos, las notificaciones de la bandeja y las nativas, y la documentación están localizadas de forma nativa; el primer inicio se ajusta automáticamente a la configuración regional de tu sistema (con inglés por defecto en caso contrario) y puede cambiarse en cualquier momento en Ajustes.

## Vista previa de la aplicación

El banco de trabajo rediseñado, con barra lateral izquierda, unifica **Overview**, **Collab**, **Connection**, **Permissions**, **Cross-Device** y **Logs**, con una barra de título oscura sin marco en Windows. Haz clic en **Connect Agent** en el pie inferior izquierdo para conectar Claude Code, Codex, Antigravity, Cursor y otros agentes compatibles con MCP al MCP local que solo escucha en loopback, y revisa después los diffs, las dependencias y las fusiones directamente en el lienzo de **Collab**.

<table>
  <tr>
    <td width="33%" align="center">
      <a href="assets/readme/en/collab-canvas.png"><img src="assets/readme/en/collab-canvas.png" alt="Lienzo interactivo de dependencias en DAG con panel inspector redimensionable que muestra los enlaces entre tareas, la revisión de diffs de Git y el traspaso inverso"></a><br>
      <sub>Lienzo Collab · Dependencias en DAG, diffs objetivos y traspasos</sub>
    </td>
    <td width="33%" align="center">
      <a href="assets/readme/en/connect-agent.png"><img src="assets/readme/en/connect-agent.png" alt="Página Connect Agent que muestra el interruptor del MCP local solo en loopback, los agentes conectados y fragmentos de configuración con un clic"></a><br>
      <sub>Connect Agent · MCP en loopback y configuración con un clic</sub>
    </td>
    <td width="33%" align="center">
      <a href="assets/readme/en/setup-guide.png"><img src="assets/readme/en/setup-guide.png" alt="Página Connection que elige los puntos de conexión según la exposición, con el modo Tailscale Serve solo dentro de la Tailnet y tokens para varios Muse"></a><br>
      <sub>Modo de conexión · Serve solo en Tailnet / Funnel y tokens</sub>
    </td>
  </tr>
  <tr>
    <td width="33%" align="center">
      <a href="assets/readme/en/token-editor.png"><img src="assets/readme/en/token-editor.png" alt="Ventana modal para editar el token de Muse que muestra el interruptor de colaboración, los interruptores de operaciones acotadas y las casillas del árbol de carpetas"></a><br>
      <sub>Permisos acotados · Colaboración, operaciones y árbol de carpetas</sub>
    </td>
    <td width="33%" align="center">
      <a href="assets/readme/en/file-access.png"><img src="assets/readme/en/file-access.png" alt="Página Permissions que muestra la autorización de carpetas, el sandbox nativo de comandos y los ajustes de aprobación remota entre dispositivos"></a><br>
      <sub>Permisos y entre dispositivos · Sandbox, enrutamiento y PIN</sub>
    </td>
    <td width="33%" align="center">
      <a href="assets/readme/en/timed-grant-dialog.png"><img src="assets/readme/en/timed-grant-dialog.png" alt="Ventana modal de confirmación de la aprobación automática temporizada por niveles que muestra la selección de tokens de varios Muse, los niveles Sandbox Auto y Full Access, los días personalizados y el desglose estructurado del riesgo"></a><br>
      <sub>Aprobación automática temporizada · Varios Muse y riesgo por niveles</sub>
    </td>
  </tr>
</table>

### Consola de aprobación remota entre dispositivos (web)

No necesitas una aplicación cliente en tu teléfono ni en tu segunda computadora: abre la URL `/approval` del equipo de destino en cualquier navegador y empareja con un código de un solo uso válido durante 3 minutos para aprobar tareas de colaboración, traspasos inversos y comandos en tiempo real, gestionar la aprobación automática temporizada o activar la desactivación de emergencia de tokens de nivel L1 (disponible incluso cuando la ejecución remota de comandos permanece desactivada):

<table>
  <tr>
    <td width="50%" align="center">
      <a href="assets/readme/en/web-approval-login.png"><img src="assets/readme/en/web-approval-login.png" alt="Pantalla de inicio de emparejamiento de la consola de aprobación remota con la entrada del código de emparejamiento de un solo uso de 3 minutos, el nombre del dispositivo y el aviso de aislamiento fuera de banda"></a><br>
      <sub>Inicio de emparejamiento · Código de un solo uso de 3 minutos y aviso fuera de banda</sub>
    </td>
    <td width="50%" align="center">
      <a href="assets/readme/en/web-approval-console.png"><img src="assets/readme/en/web-approval-console.png" alt="Vista en vivo de la consola de aprobación remota que muestra las tareas pendientes y los comandos de alto riesgo con verificación por PIN, el interruptor de aprobación automática temporizada, la desactivación de emergencia de tokens L1 y las ejecuciones recientes paginadas"></a><br>
      <sub>Consola en vivo · Aprobación en tiempo real, PIN, interruptor de emergencia L1 y paginación</sub>
    </td>
  </tr>
</table>

Todas las capturas anteriores se tomaron de MuseLink `v0.7.0` usando nombres de dispositivos, carpetas, URL, tokens, tareas y estadísticas de actividad de demostración sintéticos: no se incluye ningún dato real del entorno.

## Funciones

| Función | Qué hace |
| --- | --- |
| Colaboración con agentes locales (beta) | Asigna tareas asíncronas desde Muse a agentes de programación locales (Claude Code, Codex, Antigravity, Cursor, etc., con asignación opcional por herramienta y protección contra reclamaciones indebidas) mediante un MCP local solo en `127.0.0.1` y una bandeja de entrada controlada, con espacios de tareas, un lienzo interactivo en DAG con corte en cascada ante fallos, aislamiento gestionado en worktrees de Git y revisión objetiva de diffs, revisión del plan y preguntas y respuestas de aclaración, traspaso entre agentes a mitad de tarea, entregas bidireccionales de imágenes y archivos de ≤10 MiB, ejecución opcional mediante CLI local y orientación ante conflictos de fusión. |
| Conexión remota segura | No requiere IP pública estática ni redirección de puertos: usa Tailscale Funnel por defecto y también admite Tailscale Serve (solo dentro de la Tailnet, sin exposición pública) y túneles con nombre de Cloudflare en tu propio dominio para el acceso cifrado de Muse. |
| Colaboración entre varios dispositivos | Conecta al mismo tiempo varias computadoras con Windows, Linux y macOS; cada dispositivo tiene su propio nombre, su conector y su token dedicado, de modo que puedes dirigirte a él por su nombre en Muse sin confusiones, con cambio de nombre en línea y sincronización de la confirmación. |
| Permisos de archivos | Autoriza carpetas seleccionadas y sus subcarpetas, o elige entre las unidades fijas locales, con protección integrada para credenciales y rutas sensibles del sistema. |
| Herramientas remotas de archivos | Permite que Muse busque rápidamente por nombre de archivo, liste carpetas, lea y escriba archivos y cree carpetas, con lectura de archivos grandes por fragmentos y transmisión binaria en bruto con `raw=1`. |
| Ejecución controlada de comandos | Desactivada por defecto; cuando se activa, permite que Muse ejecute de forma remota herramientas de desarrollo y shells controladas (`powershell`/`cmd` en Windows, `sh`/`bash` en Linux, `zsh`/`bash`/`sh` en macOS) dentro de subcarpetas de proyecto autorizadas, bajo un sandbox con escritura restringida en Windows / Linux / macOS, aprobaciones de 3 niveles y aprobación remota opcional entre dispositivos con aprobación automática temporizada por niveles. |
| Tokens dedicados | Emite tokens separados para varios Muse en **Connection** (guardados solo como hashes SHA-256, con revelación de una sola vez), acota por token las operaciones y las carpetas, copia instrucciones de configuración a medida, actívalos, rótalos o revócalos de forma individual, sincroniza automáticamente los nombres de Muse y audita las fuentes de las llamadas con redacción automática de tokens. |
| Controles de escritorio | Línea de tiempo unificada de registros **All types** que fusiona los eventos de acceso y de ejecución con tipos de filtro (All types / File operations / Command execution / Approvals / Access logs / Runtime logs), búsqueda por palabras clave y plegado por defecto de las sondas repetidas `health 200`; inspecciona el uso de disco, limpia o exporta registros (`JSONL`/`CSV`) y gestiona el índice local de archivos en **Settings → Data**; admite comprobaciones silenciosas de actualizaciones en segundo plano, notificaciones nativas de actualización en el escritorio en Windows / macOS / Linux (activables en Settings), un acceso directo en el menú de la bandeja al diálogo de actualización, ventanas modales sincronizadas del registro de cambios y de las notas de versión dentro de la aplicación, inicio silencioso al arrancar el sistema, minimización configurable a la bandeja al cerrar, cierre limpio de los procesos hijos al salir e interfaz en 简体中文 / English / 日本語 / 한국어. |

## Descargar e instalar

Elige una compilación para Windows x64, Linux x64 o macOS Universal (Apple Silicon e Intel) en [GitHub Releases](https://github.com/Aenvo/MuseLink/releases/latest) (las compilaciones de Windows requieren WebView2).

| Compilación | Descargar y ejecutar |
| --- | --- |
| Windows Portable | Descarga `MuseLink-<version>-windows-x64-portable.zip`, extrae todo el archivo y ejecuta `muse-connector.exe` (admite avisos de actualización con enlace directo de descarga). |
| Windows Installer | Descarga `MuseLink-<version>-windows-x64-setup.exe` y ejecuta el instalador (admite actualizaciones dentro de la aplicación verificadas con Minisign y reinicio automático en **About → Check for updates**). |
| Linux AppImage | Descarga `MuseLink-<version>-x86_64.AppImage`, hazlo ejecutable y ejecútalo directamente (admite actualizaciones dentro de la aplicación verificadas con Minisign y reinicio automático, además de información de actualización incrustada y `.zsync` para AppImageUpdate). |
| Linux deb | Descarga `MuseLink-<version>-linux-x64.deb` e instálalo mediante tu gestor de paquetes (admite avisos de actualización, notas de versión y enlaces directos de descarga). |
| macOS Installer (Universal) | Descarga `MuseLink-<version>-macos-universal.dmg`, ábrelo y arrastra `MuseLink.app` a `Applications` (Apple Silicon e Intel; se recomienda macOS 13+ para el estilo completo de la interfaz, binario nativo compatible con Apple Silicon 11.0+ / Intel 10.13+; admite avisos de actualización y enlaces directos de descarga). |
| macOS Portable (Universal) | Descarga `MuseLink-<version>-macos-universal.app.zip` y extrae `MuseLink.app` directamente. |

Usa el archivo `SHA256SUMS.txt` de la misma versión para verificar tu descarga. Los ejecutables e instaladores de MuseLink no están firmados, de modo que Windows puede mostrar un aviso de editor desconocido. Se ha solicitado la firma de código gratuita para las versiones de Windows a la [SignPath Foundation](https://signpath.org); consulta [CODE_SIGNING_POLICY.md](./CODE_SIGNING_POLICY.md) para conocer la política de firma.

> **Nota importante para el primer inicio en macOS:** como las compilaciones de macOS están actualmente firmadas de forma ad hoc y no están certificadas con un Apple Developer ID, Gatekeeper bloquea en el primer inicio las compilaciones descargadas desde el navegador:
> 1. Intenta abrir `MuseLink.app` una vez, ve después a **System Settings → Privacy & Security**, desplázate hasta **Security** y haz clic en **Open Anyway**.
> 2. Si macOS Sequoia (15+) sigue indicando que la aplicación «está dañada y no puede abrirse», borra una vez el atributo de cuarentena de la descarga en Terminal:
>    ```bash
>    xattr -dr com.apple.quarantine /Applications/MuseLink.app
>    ```
> (También puedes compilar localmente desde el código fuente: consulta [Compilar desde el código fuente → Linux](#linux) / [macOS](#macos) más abajo.)

## Inicio rápido

Para el método de conexión por defecto, instala [Tailscale](https://tailscale.com/download) e inicia sesión.

1. En **Overview** o en **Connection**, selecciona **Start guide**.
2. Elige las carpetas o unidades que vas a autorizar. En el modo de unidades, todas las unidades fijas locales disponibles están seleccionadas por defecto. Abre el menú para reducir la selección.
3. Genera un token de Muse y prepara el método de conexión que hayas elegido: autoriza el acceso público para Funnel, confirma que la computadora en la nube de Muse que envía las solicitudes está unida a la misma Tailnet para Serve, o configura un dominio y un túnel con nombre en **Connection** para Cloudflare; inicia después la conexión y verifica el punto de conexión.
4. Guarda un nombre de dispositivo para esta computadora y envía las instrucciones de conexión a Muse. Confirma que Muse usa el nombre para crear o actualizar el conector y pega después el token en la tarjeta de seguridad que Muse te devuelve.
5. Elige un archivo no sensible dentro del alcance autorizado y comprueba el contenido que Muse devuelve.
6. **(Opcional) Conecta un agente de programación local**: haz clic en **Connect Agent** en la barra lateral inferior izquierda, copia la configuración MCP o el comando de CLI en tu agente de programación compatible con MCP (como Claude Code, Codex, Antigravity, Cursor y más; se enlaza estrictamente a `127.0.0.1`; Claude Code, Codex y Antigravity `agy` admiten el lanzamiento automático gestionado por herramienta y la verificación de **Custom path**, y tanto los complementos de Claude Code para VS Code / Cursor como la CLI integrada de Codex Desktop también se detectan automáticamente), asigna después tareas desde Muse (con opción de dirigirlas a un agente concreto con protección contra reclamaciones indebidas, exponiendo solo identificadores abstractos de herramienta y nunca rutas locales) y aprueba, reasigna si hace falta, revisa los diffs y fusiona desde el banco de trabajo **Collab**.

   En **Connect Agent → Manage models** puedes guardar un modelo por defecto por herramienta (Claude Code, Codex, Antigravity) sin modificar la configuración propia de la CLI, o abrir el desplegable junto a **Run now** para cambiar la herramienta y el modelo en una sola ejecución (Codex carga automáticamente los modelos locales en caché, Claude muestra los modelos y alias configurados y Antigravity obtiene `agy models` bajo demanda). MuseLink registra los modelos configurados y los informados por la CLI solo en tu registro local (nunca se envían al exterior; el enrutamiento del proveedor sigue determinado por la CLI) en **Activity & workspace**; si una CLI gestionada sale sin enviar un resultado, la tarea muestra **Interrupted**, de modo que puedes confirmar **Reopen task** y conservar los cambios existentes.

Cuando conectes varias computadoras, dale a cada una un nombre de dispositivo distinto, su propio conector y su propio token. Pide a Muse el dispositivo por su nombre, por ejemplo: «Busca `hello.txt` en Laptop». Para cambiar el nombre de un dispositivo conectado, guarda el nombre nuevo en **Connection**, copia después las instrucciones de cambio de nombre y pégalas en Muse. El estado pendiente se borra cuando Muse envía su confirmación. También puedes comprobar el nombre nuevo en Muse y confirmarlo manualmente en **Connection**.

La indexación de archivos comienza en segundo plano después de que guardas los permisos por primera vez (en el modo **Automatic** por defecto, Windows prefiere el Everything incluido, macOS prefiere Spotlight del sistema con reserva integrada y Linux usa el índice de directorios integrado; en **Settings → Data → Search engine** puedes cambiar en cualquier momento a **Built-in index only** para detener de inmediato los procesos gestionados de Everything, o a **External search command (JSON v1: `query` es una palabra clave de nombre de archivo o carpeta que coincide como subcadena literal sin distinguir mayúsculas cuando `regex=false` y `case_sensitive=false`, y vacía coincide con todo)** —solo configuración local de escritorio, invocada directamente como una matriz `argv` sin shell, con variables de entorno depuradas, limpieza por tiempo de espera y de árbol de procesos, protección dinámica de escritura sobre el binario y los scripts configurados, y filtrado posterior estricto contra los alcances autorizados, las rutas sensibles y los tokens de subcarpeta). Crea, rota, activa, revoca o acota tokens individuales de Muse en **Connection**; gestiona los datos locales, el uso y las reconstrucciones del índice de archivos, la selección y la prueba del motor de búsqueda, la limpieza y exportación de registros y la revocación masiva de tokens en **Settings → Data**. Configura el idioma de visualización (detectado automáticamente a partir de la configuración regional del sistema en el primer inicio, con inglés por defecto fuera de las configuraciones regionales en chino, japonés y coreano), el inicio silencioso al arrancar, la minimización a la bandeja al cerrar y las notificaciones nativas de actualización en el escritorio en **Settings → General**. Si todavía necesitas la compatibilidad temprana con File Bridge (`/api/*`), activa la interfaz heredada `/api` y gestiona su token separado en **Settings → Compatibility** (no es necesario para los usuarios de MuseLink v0.1.0+).

**Sustituir una carpeta compartida.** Añade la carpeta nueva y verifica el guardado antes de retirar la antigua. Mantén seleccionada al menos una unidad al cerrar la lista de unidades. Cambiar a una lista de carpetas vacía, cancelar el selector o un guardado fallido deja en vigor el alcance anterior. Puedes restaurar la selección guardada.

**Las exportaciones de registros** toman por defecto las últimas 1.000 entradas por tipo. Activa «Include older archived logs» para transmitir y filtrar de forma nativa los archivos locales conservados mientras se registra la información de cobertura en la instantánea del entorno. Mientras la sincronización está en pausa, la tabla permanece congelada y las exportaciones siguen leyendo los registros coincidentes más recientes; si una lectura falla, reinténtalo o confirma la exportación de las entradas disponibles (incluidas las que solo están en memoria) dentro del límite de 32 MiB. La limpieza selectiva por Muse solo borra las entradas coincidentes por `token_id` una vez verificado el almacén de tokens, conservando los registros históricos de propietario desconocido y todos los registros de ejecución.

## Límites de acceso y conexión

- **Colaboración con agentes locales y aislamiento del MCP en loopback (beta)**: el servidor MCP local se enlaza estrictamente a `127.0.0.1` con un token dedicado `mcp_` y nunca se expone a través de túneles públicos; solo los tokens de Muse a los que se les conceda `agent_tasks`, con una raíz local legible y escribible, pueden asignar tareas, y la consulta de capacidades (`GET /agent/v1/agent-tasks/capabilities`) devuelve únicamente identificadores abstractos de herramienta sin exponer rutas ni configuraciones locales. Las ediciones de código se ejecutan por defecto dentro de worktrees de Git gestionados por tarea, comprobando las rutas sensibles y conservando el trabajo sin confirmar de tu copia principal antes de fusionar. La identidad del trabajador es autodeclarada por los clientes locales y no verificada (indicado en los metadatos de la API y en las descripciones al pasar el cursor), y las revisiones se anclan a la evidencia de Git recopilada de forma independiente por MuseLink (si la recopilación queda incompleta, se marca explícitamente con avisos de desviación). Los traspasos inversos (`agent_to_muse`) permanecen estrictamente ocultos para Muse hasta que se aprueban local o remotamente; las comprobaciones de solo lectura del origen del traspaso local permiten las carpetas autorizadas y los directorios de worktree y de traspaso propiedad de la tarea (bloqueando `.git`, las credenciales y `record.json`), al tiempo que rechazan el recorrido de rutas y las rutas no autorizadas. La consola de aprobación remota entre dispositivos (`/approval`) está desacoplada de la ejecución remota de shell, de modo que puedes aprobar tareas de colaboración y traspasos inversos incluso mientras los comandos remotos permanecen desactivados.

- **Protección de archivos y de rutas sensibles**: las operaciones de archivos de Muse siguen el alcance de acceso guardado y los permisos de la cuenta actual del sistema operativo. La selección de carpetas elimina duplicados según la identidad del directorio en el sistema de archivos, de modo que las carpetas que difieren solo en mayúsculas y minúsculas en volúmenes sensibles a ellas pueden autorizarse por separado. Los directorios de credenciales, las configuraciones que contienen tokens y los almacenes de credenciales del navegador (como `~/.muse-bridge`, `~/.ssh`, `~/.aws`, `~/.gnupg`, `~/.docker`, `~/.kube`, `~/.azure`, gcloud, `~/.npmrc`, `~/.pypirc`, `~/Library/Keychains` en macOS y los contenedores de credenciales de Chrome / Edge / Firefox) están excluidos por defecto, y las carpetas del sistema, las carpetas de inicio automático, los perfiles de shell, `.gitconfig` y el directorio de la aplicación (incluidos los paquetes `.app` de macOS) están protegidos contra escritura por defecto. Las lecturas y las escrituras atómicas se verifican a través de descriptores abiertos del sistema operativo. En Windows, tanto el modo de carpetas como el modo Manage local disks admiten adjuntar recursos compartidos de red LAN SMB/UNC (las unidades asignadas se normalizan a rutas UNC canónicas; limitados estrictamente a la lectura, escritura y listado de archivos y a la búsqueda bajo demanda (las búsquedas mixtas locales y de red admiten paginación con cursor, requieren una consulta nueva si cambian el índice o el alcance y hacen cumplir el aislamiento de tokens acotados a subcarpetas) con `exec` desactivado, excluidos de la supervisión en segundo plano de Everything y aislados por raíz, de modo que un recurso compartido sin conexión devuelve HTTP 503 sin frenar el inicio ni interrumpir las unidades locales; ten en cuenta que los clientes SMB no pueden detectar enlaces simbólicos del lado del servidor ni impedir ediciones concurrentes remotas en el equipo que aloja el recurso compartido).
- **Volúmenes de red en macOS**: tanto el modo de carpetas como el de discos locales admiten recursos compartidos SMB, NFS y WebDAV montados. Las carpetas de red permiten lecturas, escrituras y búsquedas bajo demanda autorizadas, al tiempo que desactivan la ejecución de comandos; expulsar un recurso compartido conserva su concesión, una carpeta local en la misma ruta no puede heredar esa concesión ni suministrar archivos para el traspaso inverso, y volver a montarlo en la ruta original reanuda el acceso automáticamente. En **Permissions → Add network folder**, elige una carpeta de un recurso compartido montado o introduce su ruta montada (por ejemplo, `/Volumes/Share/Design`); si la lista está vacía, haz clic en **Open Finder** y pulsa ⌘K para conectarte a un servidor, y vuelve después para confirmar y guardar. El estado de montaje refleja la tabla de montajes del sistema y no garantiza que el servidor esté actualmente alcanzable.
- **Sandbox con escritura restringida por espacio de trabajo**: la ejecución local de comandos es compatible con Windows, Linux y macOS y está desactivada por defecto; actívala en **File Access** con al menos un alcance autorizado legible y escribible antes de que las instrucciones de configuración de Muse anuncien las herramientas de comandos (vuelve a copiar las instrucciones de configuración después de activarla). En Windows, los comandos se ejecutan bajo `CreateRestrictedToken(WRITE_RESTRICTED)` + SID SHA-256 por espacio de trabajo + límites de `JobObject`, bloqueando `.git/hooks` y `.git/config` en solo lectura y manteniendo descriptores de guarda no heredables y sin borrado durante la ejecución para bloquear los intentos de elusión mediante el cambio de nombre o el borrado de `.git` o de los hooks (ten en cuenta que los SID `Everyone` y `RESTRICTED` permanecen en el token restringido, de modo que las ubicaciones escribibles por esos SID siguen siendo escribibles). En Linux, MuseLink prefiere `bubblewrap` (sistema de archivos raíz en solo lectura, solo el espacio de trabajo escribible y el directorio temporal por trabajo, `--unshare-pid --die-with-parent`, bloqueo en solo lectura de `.git/hooks` y enmascaramiento con `--tmpfs` de `~/.muse-bridge` / `~/.ssh`, etc.) y recurre automáticamente al LSM Landlock nativo del kernel (kernel ≥ 5.13) cuando `bwrap` o los espacios de nombres de usuario sin privilegios no están disponibles. En macOS, MuseLink genera dinámicamente perfiles Seatbelt (`/usr/bin/sandbox-exec`) con escritura restringida (denegando por defecto las escrituras fuera del espacio de trabajo y del directorio temporal por trabajo, bloqueando `.git/hooks` y `.git/config` en solo lectura y bloqueando los intentos de elusión mediante el cambio de nombre, el desenlace o la sobrescritura de `.git`, bloqueando las escrituras en `LaunchAgents`/`LaunchDaemons` y enmascarando `~/.muse-bridge`, `~/.ssh`, `~/Library/Keychains`, etc.). Tanto Linux como macOS usan grupos de procesos dedicados (`setsid`/`killpg`) para el cierre completo del árbol de procesos. Las raíces desnudas de unidad o de sistema de archivos se rechazan en todas las plataformas, las variables de entorno internas y las que parecen credenciales se eliminan, y la inicialización del sandbox falla en modo cerrado sin recurrir en silencio a la ejecución sin sandbox.
  - Una comprobación del sandbox fallida pausa la ejecución de comandos. Usa Check again en File Access o reinicia MuseLink. Una comprobación correcta reanuda la ejecución solo si estaba activada previamente.
- **Modelo de riesgo de 3 niveles, aprobación remota entre dispositivos y aprobación automática temporizada**:
  - **Permitido automáticamente**: los comandos estándar de solo lectura y de compilación y prueba del proyecto (como `git status`/`diff`/`log`, `cargo test`/`check`, `pnpm build`, `pytest`) se ejecutan sin interrumpirte y devuelven HTTP 200 directamente cuando terminan rápidamente; los comandos directos puramente de solo lectura omiten por completo las ACL de escritura del espacio de trabajo.
  - **Aprobación por sesión de proyecto y diagnósticos de solo lectura**: el primer uso de una shell controlada (`powershell`/`cmd` en Windows, `sh`/`bash` en Linux, `zsh`/`bash`/`sh` en macOS), los diagnósticos puramente de solo lectura (`sc query`/`reg query`/`wevtutil qe` en Windows, `systemctl status`/`journalctl` en Linux, `launchctl list`/`sw_vers` en macOS), las instalaciones o actualizaciones de paquetes o `git push` en un proyecto despiertan el diálogo local de aprobación (o se envían a las consolas de aprobación remota emparejadas; el tiempo de espera unificado de 3 minutos / 180 s en escritorio y web deniega por defecto) con sondeo largo mediante `GET /agent/v1/exec/<job_id>?wait_ms=20000`. Elige **Allow once** o **Allow project this session** (válido durante 4 horas, estrictamente acotado por carpeta y revocable en cualquier momento mediante **Revoke session grants** en **File Access**).
  - **Confirmación única siempre**: las rutas sensibles (incluidos `.git/hooks`, `~/.ssh`, `~/.muse-bridge`, `~/Library/Keychains`, `LaunchAgents`), el recorrido al directorio padre (`..`), el push forzado, el borrado recursivo o forzado, las herramientas que modifican el sistema o elevan privilegios (`sudo`, `systemctl restart`, `launchctl unload`, `security`, `osascript`, etc.), los scripts ofuscados, los cargadores de descargas o las solicitudes `unsandboxed` siempre requieren aprobación de un solo uso con las concesiones de sesión desactivadas.
  - **Consola de aprobación remota entre dispositivos y aislamiento fuera de banda (`/approval`, desactivada por defecto)**: actívala opcionalmente en **File Access** en Windows / Linux / macOS (todas las rutas `/approval/*` devuelven 404 cuando está desactivada). Diseñada en torno al aislamiento de credenciales fuera de banda y al privilegio mínimo:
    - **Aislamiento bidireccional de credenciales**: `/approval/*` rechaza estrictamente cualquier solicitud que lleve una cabecera `Authorization`, de modo que el token de agente `mfa_` de Muse **no puede acceder a la consola, aprobar sus propios comandos ni activar la aprobación automática**. A la inversa, los navegadores emparejados poseen solo una cookie de sesión `mas_` con `HttpOnly; SameSite=Strict` (`Secure` sobre HTTPS) que no puede llamar a ningún punto de conexión de archivos o comandos `/agent/v1/*`.
    - **Refuerzo contra fuerza bruta, CSRF, XSS y clickjacking**: los navegadores se emparejan usando un código de un solo uso de alta entropía, válido durante 3 minutos y solo en memoria (de un solo uso, con bloqueo por límite de frecuencia). Todas las solicitudes que cambian el estado hacen cumplir `X-MuseLink-CSRF` y las comprobaciones de `Sec-Fetch-Site` / `Origin`, junto con una CSP estricta, `X-Frame-Options: DENY`, `X-Content-Type-Options: nosniff` y `Cache-Control: no-store`. En disco, `remote-approval.json` guarda solo hashes con sal y un hash SHA-256 con sal del PIN con 100.000 iteraciones, está protegido por las exclusiones de rutas sensibles (ilegible para la IA) y los valores `mas_` se redactan de los registros de auditoría.
    - **Límite L1 de solo reducción y configuración recomendada**: **Configuración recomendada: Tailscale Serve (solo Tailnet) + PIN independiente de alto riesgo**. Con túneles públicos (Funnel / Cloudflare), la página de emparejamiento de `/approval` es alcanzable públicamente: activa siempre un PIN de alto riesgo (MuseLink también avisa directamente en los ajustes de Connection y de Remote Approval cuando la exposición pública no tiene PIN). Admite el enrutamiento **Remote preferred / Remote only / Notify both** (Remote preferred suprime el robo de foco local mientras está minimizado y recurre a lo local cuando no hay conexión; Remote only nunca recurre a lo local), la verificación del PIN de alto riesgo (Deny y la parada de emergencia permanecen sin PIN) y la desactivación de emergencia L1 de tokens individuales de Muse: **está prohibido añadir o ampliar de forma remota las carpetas de `AccessPolicy` del equipo**.
    - Remote preferred espera seis segundos después de que se desconecta el último cliente remoto. Si ningún cliente se reconecta, el escritorio te avisa una vez de las solicitudes pendientes y no vencidas que aún no hayan activado un aviso local. Remote only omite esta reserva.
  - **La aprobación automática temporizada** preselecciona un Muse solo cuando se abre el diálogo. Actualizar nunca añade selecciones. Cambiar el objetivo, el nivel o la duración requiere una confirmación nueva. Elige 15, 30 o 60 minutos, o introduce de 1 a 24 horas enteras. Si cambias a la aprobación automática completa con varios Muse seleccionados, elige de nuevo un solo Muse.
    - Las concesiones del sandbox pueden cubrir varios tokens o durar de 1 a 7 días enteros. Por encima de 24 horas, espera cinco segundos y vuelve a introducir el número de días. La aprobación remota también comprueba tu PIN si está configurado. El acceso completo se limita a un Muse cada vez y a 24 horas. Vuelve a introducir el número de horas por encima de cuatro horas.
    - En escritorio y web, Select all revoca solo las concesiones que seleccionaste. Las concesiones nuevas, renovadas, sustituidas o reemitidas y sus trabajos no se ven afectados. Abortar los comandos en ejecución de las concesiones seleccionadas está marcado por defecto (y puede desmarcarse según sea necesario), mientras que borrar las sesiones de proyecto de 4 horas es opcional.
    - Las concesiones se mantienen en memoria. Ambas interfaces muestran una cuenta atrás. El vencimiento usa relojes monotónico y de pared y queda auditado. Reiniciar, actualizar, pausar la conexión, desactivar la ejecución o desactivar un token borra las concesiones afectadas.
- **Interruptor de emergencia, redacción y cierre limpio**: desactivar la ejecución de comandos o pausar la conexión cancela de inmediato todos los comandos en ejecución y las aprobaciones pendientes y termina los árboles de procesos hijos; desactivar, rotar o revocar un token individual de Muse cancela solo los trabajos y las concesiones de sesión de ese token sin interrumpir a otros Muse conectados; restringir el acceso a archivos guardado detiene igualmente los comandos en ejecución (incluidos los procesos hijos) y revoca las aprobaciones y sesiones de los proyectos que pierden el acceso (las escrituras anteriores permanecen en disco mientras otros proyectos autorizados siguen ejecutándose). Los registros de auditoría y de ejecución redactan automáticamente los tokens `mfa_`, registran la fuente del token que llama, toman por defecto una línea de tiempo fusionada **All types** con las sondas repetidas `health 200` plegadas, y pueden filtrarse por **Muse source**, así como por **File operations**, **Command execution**, **Approvals** (incluidas las aprobaciones vencidas y las concesiones temporizadas), **Access logs** o **Runtime logs**, y exportarse (`JSONL`/`CSV`). Salir de MuseLink cierra limpiamente los procesos hijos gestionados de `Everything.exe`, `cloudflared` y de comandos mediante los JobObjects de Windows.
- **Cambios de permisos y compatibilidad heredada con `/api`**: cuando autorizas archivos por primera vez, Muse puede buscar, leer y escribir dentro de ese alcance. Cambiar a carpetas seleccionadas conserva solo las operaciones cubiertas por tu concesión anterior; cambiar de carpetas a unidades requiere confirmar todas las operaciones en las unidades seleccionadas. La interfaz heredada `/api` del File Bridge temprano está desactivada por defecto (todas las rutas `/api/*` devuelven 404 y no se genera automáticamente ningún token heredado, dejando `/agent/v1` como única superficie pública; las actualizaciones puramente heredadas de File Bridge permanecen activadas automáticamente). Actívala en **Settings → Compatibility** cuando sea necesario: permanece acotada a las carpetas seleccionadas o a una configuración heredada existente sin afectar al acceso actual de Muse a las unidades, conserva los ajustes heredados de solo lectura y requiere una cadena explícita `content` en las solicitudes heredadas `/api/write` (envía `"content": ""` para los archivos vacíos).
- **Tokens para varios Muse, diagnósticos y túneles**: un mismo equipo puede emitir tokens separados para varios Muse (guardados en disco solo como hashes SHA-256; el texto plano se muestra una vez en la creación o en la rotación individual, con copia al portapapeles con privacidad, y los archivos heredados `agent-token` migran automáticamente al actualizar). Cada token puede acotar operaciones y subconjuntos de carpetas, activarse, rotarse o revocarse de forma independiente, y sincronizar su nombre de Muse mediante `POST /agent/v1/client/identity`, junto con una nota local inmutable para la IA que se muestra en los diálogos de aprobación y en los registros de auditoría. Cada token activo y autenticado de Muse también tiene acceso integrado a registros de diagnóstico aislados mediante `GET /agent/v1/logs` (sin interruptor adicional; los archivos de registro en bruto de `~/.muse-bridge` permanecen protegidos, las entradas de auditoría están estrictamente aisladas por el `token_id` que llama, con `/approval/*`, otros tokens y los identificadores de dispositivos remotos eliminados, y los registros de ejecución solo exponen eventos de túnel, índice, salud y servicio redactados de una lista blanca, con un tope de 30 a 50 entradas y ≤ 32 KiB). En Linux y macOS, el directorio privado de credenciales (`0700`) y los archivos de token (`0600`) hacen cumplir permisos solo para el propietario. Las sondas locales y del punto de conexión usan una credencial de sonda efímera y solo en memoria, restringida estrictamente a `GET /agent/v1/health`, sin importar cuántas carpetas estén autorizadas; los Muse autenticados también pueden consultar el punto de conexión de solo lectura `GET /agent/v1/connection` para conocer el proveedor de túnel activo, la exposición (`tailnet` frente a `public`), el puerto HTTPS, los indicadores de preparación `tailscale_cli_ready` / `cloudflare_configured` y la postura de aprobación remota y PIN (sin revelar nombres de equipo, identificadores de túnel ni rutas locales), y solicitar cambios controlados de túnel mediante `POST /agent/v1/connection/switch-request` (nunca en silencio: siempre devuelve `202 Accepted` y abre un diálogo dedicado de confirmación local en el escritorio, cambiando unos 500 ms después de la aprobación local; Cloudflare sin configurar devuelve `409` con orientación paso a paso del asistente local sin pasar nunca credenciales a través de la IA, y los ajustes de Cloudflare configurados previamente se conservan al volver a Tailscale); los fallos transitorios siguen reintentándose con espera acotada hasta dos minutos, mientras que los conflictos de puerto o de asignación pausan los reintentos automáticos y pueden recuperarse mediante **Retry now** una vez resueltos. Los túneles con nombre gestionados de Cloudflare verifican la preparación del borde mediante el `/ready` local y muestran el estado del proceso, la conexión del borde, la hora de comprobación del punto de conexión y diagnósticos clasificados (sin registrar la salida en bruto de las herramientas). Si la computadora en la nube de Muse está unida a la misma red de Tailscale que esta máquina y no quieres exposición pública, cambia a **Tailscale Serve (solo Tailnet)** en **Connection**; en caso contrario, usa Tailscale Funnel o un túnel con nombre de Cloudflare. Tailscale Funnel admite los puertos `443` (por defecto), `8443` y `10000`, mientras que Tailscale Serve admite puertos HTTPS personalizados (`1–65535`), de modo que puede coexistir con otros servicios en el puerto `443` (si el puerto elegido ya tiene una regla coincidente de `tailscale serve`, el modo Funnel se niega a convertirla automáticamente en Funnel público y te pide cambiar; el modo Serve se niega igualmente a tomar un punto de conexión Funnel público activo; las asignaciones manuales coincidentes existentes se toman prestadas, de modo que pausar o salir detiene la API local conservando las reglas manuales o modificadas externamente). Los túneles con nombre de Cloudflare requieren un dominio disponible en tu cuenta; actualiza la URL en Muse cada vez que cambiar de proveedor o de puerto modifique el punto de conexión.
- **Límites de tamaño de archivo, lecturas de archivos grandes y escrituras condicionales**: `/agent/v1/read` admite lecturas JSON de archivos completos de hasta **10 MiB** y devuelve un `edit_version` con el hash del contenido tanto en las lecturas de archivo completo como en las respuestas de `/agent/v1/write`; pasa `if_version` al actualizar un archivo existente para rechazar las escrituras concurrentes dentro de la misma instancia de MuseLink con HTTP 412, de modo que quienes llaman puedan volver a leer y fusionar (los editores locales externos no participan en este bloqueo de confirmación). También admite la lectura por fragmentos con `offset`/`limit`, **sin un límite duro de tamaño total del archivo** (2 MiB por defecto / 4 MiB como máximo por fragmento JSON, con comprobaciones de coherencia `if_match` / `ETag`) y la transmisión binaria en bruto con `raw=1` (sin sobrecarga Base64, hasta 32 MiB por solicitud; se recomiendan fragmentos de 4 MiB por encima de 4 MiB para la fiabilidad del túnel). Las escrituras de un solo archivo están limitadas a **10 MiB**, y la heredada `/api/read` permanece en **2 MiB** por compatibilidad con la v0.3.

## Preguntas frecuentes

### Ya existe la aplicación oficial de escritorio de Muse: ¿por qué sigo necesitando MuseLink?

La aplicación oficial de Muse permite que Muse interactúe con archivos y ventanas en una sola computadora con Windows, pero no tiene terminal ni shell para ejecutar comandos o scripts, ni aplicación de escritorio para Linux, ni gobernanza de tokens para varios dispositivos, ni orquestación de agentes de programación locales. MuseLink la complementa: **la aplicación oficial permite que Muse use tu computadora, mientras que MuseLink permite que Muse dirija tus agentes de programación locales (Claude Code, Codex, Antigravity, Cursor y más), ejecute comandos reales dentro de un sandbox con escritura restringida y gestione máquinas con Windows, Linux y macOS con tokens acotados por Muse**, todo a través del conector personalizado oficial de Muse sin tocar tu cuenta (consulta [Límites de seguridad](#límites-de-seguridad) y [Límites de acceso y conexión](#límites-de-acceso-y-conexión)).

### ¿La colaboración con agentes locales desordenará la rama de Git en la que estoy trabajando?

No por defecto. Para los repositorios Git, MuseLink crea un worktree de Git gestionado y aislado por tarea, de modo que los agentes locales trabajan en una copia separada sin tocar tu copia activa. Después de revisar el diff objetivo y aceptar la tarea, haces clic explícitamente en **Merge changes into main directory**, y MuseLink comprueba los archivos sensibles y se niega a sobrescribir las ediciones sin confirmar de tu copia principal (consulta [Límites de acceso y conexión](#límites-de-acceso-y-conexión)).

### ¿Puedo aprobar tareas de colaboración desde mi teléfono manteniendo desactivada la ejecución remota de comandos?

Sí. La consola de aprobación remota entre dispositivos (`/approval`) está desacoplada de la ejecución remota de comandos: puedes dejar los comandos remotos de shell completamente desactivados y activar `/approval` en **Permissions** únicamente para aprobar tareas de colaboración de Muse y traspasos inversos desde un teléfono u otro navegador (consulta [Límites de acceso y conexión](#límites-de-acceso-y-conexión)).

### ¿Necesito una IP pública estática o redirección de puertos en el router?

No. Las conexiones funcionan a través de Tailscale Funnel, Tailscale Serve o un túnel con nombre de Cloudflare en tu propio dominio. Si no quieres un punto de conexión público —y tu máquina en la nube de Muse está unida a la misma red de Tailscale—, elige Tailscale Serve para que el punto de conexión permanezca estrictamente dentro de tu Tailnet privada (consulta [Límites de acceso y conexión](#límites-de-acceso-y-conexión)).

### ¿MuseLink enruta el tráfico a través de servidores relé de terceros o recopila mis datos?

No. MuseLink es de código abierto bajo la licencia MIT y se ejecuta por completo en tu propia computadora, sin relé en la nube propietario ni backend de telemetría. Tus archivos y comandos viajan solo por el túnel cifrado de Tailscale o Cloudflare que configures entre tu computadora y Muse.

### ¿Usar MuseLink afectará a mi cuenta de Muse?

MuseLink nunca toca tu cuenta de Muse. Se conecta a través del conector personalizado oficial de Muse y guarda solo el hash de cada token de acceso dedicado que emitas; no guarda credenciales de la cuenta, no simula inicios de sesión ni llama a API no oficiales. El riesgo a nivel de cuenta no forma parte de esta cadena. Lo que sí debes cuidar es el lado local: mantén tus tokens en privado, abre los puntos de conexión públicos (túnel Funnel / Cloudflare) solo cuando sea necesario y prefiere Serve solo dentro de la Tailnet cuando puedas (consulta [Límites de seguridad](#límites-de-seguridad) y [Límites de acceso y conexión](#límites-de-acceso-y-conexión)).

### ¿Cómo se guardan los tokens y qué pasa si uno se filtra?

En disco solo se guardan hashes SHA-256, el texto plano se muestra una vez en la creación o en la rotación individual y los tokens se redactan automáticamente en los registros. Cada Muse recibe su propio token, con interruptores de operaciones independientes y alcance por árbol de carpetas, de modo que puedes desactivar, rotar o revocar un solo token en cualquier momento sin interrumpir a otros Muse (consulta [Límites de acceso y conexión](#límites-de-acceso-y-conexión)).

### Si el sandbox no puede iniciarse, ¿MuseLink recurre a ejecutarse sin sandbox?

Nunca. En Linux, MuseLink prefiere `bubblewrap` y recurre al LSM Landlock nativo del kernel (kernel ≥ 5.13) si `bwrap` o los espacios de nombres de usuario sin privilegios no están disponibles; si no hay ningún backend de sandbox disponible en ninguna plataforma (Windows, Linux o macOS), la ejecución de comandos se rechaza estrictamente en modo cerrado, sin degradarse nunca a la ejecución sin sandbox (consulta [Límites de acceso y conexión](#límites-de-acceso-y-conexión)).

### ¿Puede Muse aprobar sus propios comandos o ampliar las carpetas autorizadas?

No. La consola de aprobación remota entre dispositivos (`/approval`) está desactivada por defecto (devuelve 404); cuando se activa, usa una sesión de navegador fuera de banda completamente separada y rechaza estrictamente las solicitudes que llevan tokens de Muse, mientras que las sesiones de aprobación no pueden llamar a ninguna API de archivos o comandos. El control remoto también es de solo reducción (L1): nunca puede añadir ni ampliar las carpetas autorizadas en el equipo (consulta [Límites de acceso y conexión](#límites-de-acceso-y-conexión)).

### ¿Puedo conectar varias computadoras al mismo tiempo?

Sí. Puedes ejecutar MuseLink simultáneamente en máquinas con Windows, Linux y macOS; cada equipo tiene su propio nombre de dispositivo, su conector y sus tokens dedicados, de modo que puedes dirigirte a cualquier máquina por su nombre en Muse sin confusiones (consulta [Inicio rápido](#inicio-rápido)).

### ¿La ejecución de comandos está activada por defecto?

No. La ejecución de comandos es compatible con Windows, Linux y macOS, pero está desactivada por defecto en todas partes. MuseLink anuncia las herramientas de comandos a Muse solo después de que la activas explícitamente en **File Access** y autorizas al menos una carpeta de proyecto legible y escribible (consulta [Límites de acceso y conexión](#límites-de-acceso-y-conexión)).

### ¿Qué pasa si Playwright, Puppeteer u otras herramientas multiproceso fallan con «Access denied» en el sandbox?

El sandbox con escritura restringida está diseñado para comandos ordinarios de un solo proceso dentro del espacio de trabajo; bloquear los entornos multiproceso que lanzan controladores o subprocesos externos (como Playwright, Puppeteer o Electron) es el comportamiento de aislamiento esperado, no un error. Pasa `"unsandboxed": true` en `POST /agent/v1/exec` para ejecutarlo fuera del sandbox después de una aprobación explícita; MuseLink también devuelve un campo `sandbox_hint` cuando se detecta este patrón de fallo (consulta [Límites de acceso y conexión](#límites-de-acceso-y-conexión)).

### ¿Qué pasa si MuseLink se muestra conectado con Tailscale Serve, pero Muse no puede alcanzarlo o recibe una respuesta vacía?

Diagnostica en este orden: (1) **Enrutamiento del proxy del lado del cliente (compruébalo primero)**: si Muse se ejecuta dentro de un sandbox o de un entorno en la nube detrás de un proxy HTTP, las solicitudes a los equipos `*.ts.net` pueden necesitar la ruta o el puerto de proxy Tailnet dedicado de ese entorno en lugar del proxy de salida a internet por defecto; usar el proxy de salida por defecto suele cortar las conexiones sin respuesta (como `RemoteDisconnected` o `Empty reply`), imitando de cerca un equipo sin conexión o una aplicación detenida; (2) **Tailnet y certificados**: confirma que Muse y tu computadora están en la misma Tailnet, con MagicDNS y los certificados HTTPS activados en la consola de administración de Tailscale; (3) **Estado del servicio local**: verifica en la pestaña **Connection** de MuseLink que el túnel está activo y que el puerto HTTPS coincide con la URL configurada en Muse (consulta [Límites de acceso y conexión](#límites-de-acceso-y-conexión)).

### ¿Qué pasa si la autocomprobación local falla, o Tailscale pasa a Out of sync o se cae después de conectarse?

Separa dos causas habituales: (1) **Una autocomprobación local no concluyente no significa que los pares no puedan conectarse**: sondear tu propio nombre de equipo `*.ts.net` desde la misma computadora suele fallar con el enrutamiento local de proxy o VPN, o con routers sin NAT hairpinning, incluso mientras Muse puede alcanzarlo bien; puedes continuar directamente y verificar desde Muse, y MuseLink marcará la entrada como alcanzable confirmada una vez que lleguen solicitudes reales. (2) **El enrutamiento local de proxy o VPN que interrumpe la sincronización de Tailscale**: si Tailscale informa de `Out of sync`, no puede alcanzar su servidor de coordinación o agota el tiempo después de funcionar brevemente, comprueba el entorno de proxy o VPN de tu equipo (incluidos el modo TUN, la alcanzabilidad de los nodos al servidor de coordinación y las reglas de túnel dividido). Añadir reglas directas de derivación para los procesos `tailscaled`/`tailscale`/`tailscale-ipn`, `100.64.0.0/10` y los dominios `tailscale.com` / `tailscale.io` suele restaurar la estabilidad (consulta [Límites de acceso y conexión](#límites-de-acceso-y-conexión)).

### ¿Qué pasa si macOS dice que MuseLink está dañado o bloqueado por Gatekeeper?

Como los paquetes precompilados de macOS aún no están certificados con un Apple Developer ID, Gatekeeper bloquea en el primer inicio las compilaciones descargadas desde el navegador. Intenta abrir `MuseLink.app` una vez y haz clic después en **Open Anyway** en **System Settings → Privacy & Security**; en macOS Sequoia (15+), ejecuta `xattr -dr com.apple.quarantine /Applications/MuseLink.app` una vez en Terminal (consulta [Descargar e instalar](#descargar-e-instalar)).

## Compilar desde el código fuente

Después de instalar las dependencias del frontend, ejecuta `pnpm -C muse-connector test:reliability` con Chrome o ajusta `CHROME_PATH` a un ejecutable de Chromium. Las pruebas de la interfaz de escritorio y remota usan datos simulados y se ejecutan sin Tauri.

### Windows

Necesitarás Windows, WebView2, Node.js 22.12 o posterior, pnpm, la cadena de herramientas Rust MSVC y Visual Studio C++ Build Tools. Ejecuta estos comandos desde la raíz del repositorio para iniciar el desarrollo.

```powershell
pnpm -C muse-connector install --frozen-lockfile
pnpm -C muse-connector tauri dev
```

El modo de desarrollo usa ajustes locales separados y una conexión simulada. Los comandos siguientes compilan el frontend, ejecutan las pruebas y crean un instalador NSIS.

```powershell
pnpm -C muse-connector build
cargo test --manifest-path muse-connector/src-tauri/Cargo.toml --locked
pnpm -C muse-connector tauri build --bundles nsis
```

El instalador se escribe en `muse-connector/src-tauri/target/release/bundle/nsis/`. Sin `TAURI_SIGNING_PRIVATE_KEY`, añade `--config '{"bundle":{"createUpdaterArtifacts":false}}'` para un instalador local sin firmar; o ejecuta `pnpm -C muse-connector tauri build --no-bundle` para producir solo `muse-connector/src-tauri/target/release/muse-connector.exe`.

### Linux

Necesitarás una cadena de herramientas Rust, Node.js 22.12 o posterior, pnpm y estos paquetes del sistema: `build-essential`, `pkg-config`, `libwebkit2gtk-4.1-dev`, `libgtk-3-dev`, `libayatana-appindicator3-dev`, `librsvg2-dev`, `libsoup-3.0-dev`, `libxdo-dev` y `libssl-dev`. En Debian/Ubuntu:

```bash
sudo apt install build-essential pkg-config libwebkit2gtk-4.1-dev libgtk-3-dev \
  libayatana-appindicator3-dev librsvg2-dev libsoup-3.0-dev libxdo-dev libssl-dev
```

Desde la raíz del repositorio:

```bash
pnpm -C muse-connector install --frozen-lockfile
pnpm -C muse-connector build
cargo test --manifest-path muse-connector/src-tauri/Cargo.toml --locked
pnpm -C muse-connector tauri build --no-bundle
```

El binario de la versión se escribe en `muse-connector/src-tauri/target/release/muse-connector`. Para el desarrollo local de la interfaz, usa `pnpm -C muse-connector tauri dev` (la misma configuración aislada que en Windows).

**Configuración:** instala Tailscale para Linux y ejecuta `sudo tailscale set --operator=$USER` una vez; en caso contrario, la aplicación no puede configurar Funnel (la configuración de serve se deniega).

**Ejecución de comandos en sandbox:** la ejecución controlada de comandos y la aprobación remota entre dispositivos son compatibles con Linux (desactivadas por defecto). Se recomienda instalar `bubblewrap` (`sudo apt install bubblewrap`) para el aislamiento completo del sistema de archivos raíz en solo lectura, el aislamiento del espacio de nombres PID, el bloqueo en solo lectura de `.git/hooks` y el enmascaramiento de directorios sensibles; si `bubblewrap` o los espacios de nombres de usuario sin privilegios no están disponibles, MuseLink recurre automáticamente al LSM Landlock nativo de Linux (kernel ≥ 5.13) y falla en modo cerrado si ninguno está disponible.

### macOS

Necesitarás una cadena de herramientas Rust, Node.js 22.12 o posterior, pnpm y las Xcode Command Line Tools (`xcode-select --install`). Desde la raíz del repositorio:

```bash
pnpm -C muse-connector install --frozen-lockfile
pnpm -C muse-connector build
cargo test --manifest-path muse-connector/src-tauri/Cargo.toml --locked
pnpm -C muse-connector tauri build --bundles app --config '{"bundle":{"createUpdaterArtifacts":false}}'
```

El paquete de la aplicación se escribe en `muse-connector/src-tauri/target/release/bundle/macos/`. Ejecuta `pnpm -C muse-connector tauri build --no-bundle` para producir solo el binario en `muse-connector/src-tauri/target/release/muse-connector`. Para el desarrollo local de la interfaz, usa `pnpm -C muse-connector tauri dev` (la misma configuración aislada que en Windows).

**Configuración:** instala la aplicación de Tailscale desde el sitio web o desde la Mac App Store e inicia sesión; la aplicación descubre automáticamente la CLI dentro del paquete de la aplicación (`/Applications/Tailscale.app/Contents/MacOS/Tailscale`), y las instalaciones de Homebrew de `tailscale` / `cloudflared` (`/opt/homebrew/bin`) también se descubren. Cuando uses **Manage local drives (full access)** para acceder a carpetas protegidas como Desktop, Documents o Downloads, permite el aviso del sistema de macOS o concede a `MuseLink` acceso (o **Full Disk Access**) en **System Settings → Privacy & Security**.

**Ejecución de comandos en sandbox:** la ejecución controlada de comandos y la aprobación remota entre dispositivos son compatibles con macOS (desactivadas por defecto) usando el sandbox integrado `/usr/bin/sandbox-exec` (Seatbelt) con escritura restringida y sin dependencias externas: restringe las escrituras al espacio de trabajo autorizado y al directorio temporal por trabajo, bloquea `.git/hooks` y `.git/config` y enmascara `~/.muse-bridge`, `~/.ssh`, `~/Library/Keychains`, etc. Iniciar `MuseLink.app` desde Finder o desde el Dock también amplía automáticamente `PATH` con Homebrew (`/opt/homebrew/bin`), `/usr/local/bin`, `~/.cargo/bin` y otras ubicaciones estándar de herramientas de desarrollo.

**Nota:** los paquetes precompilados de macOS están actualmente firmados de forma ad hoc y no están certificados, de modo que las compilaciones descargadas desde el navegador activan Gatekeeper en el primer inicio (sigue las instrucciones de dos pasos de **Descargar e instalar** más arriba) o compila localmente desde el código fuente usando los comandos de aquí.

## Comunidad

Este proyecto enlaza a la comunidad [LINUX DO](https://linux.do/) y la reconoce, donde se comparte y se debate. Para preguntas de uso, debate general e ideas de funciones, visita [GitHub Discussions](https://github.com/Aenvo/MuseLink/discussions); para errores confirmados e informes de compatibilidad, abre un [GitHub Issue](https://github.com/Aenvo/MuseLink/issues).

## Licencia y agradecimientos

MuseLink es de código abierto bajo la [licencia MIT](./LICENSE). La API de archivos heredada se basa en el protocolo v0.3 de [muse-file-bridge](https://github.com/TTNAN/muse-file-bridge). Consulta [THIRD_PARTY_NOTICES.md](./THIRD_PARTY_NOTICES.md) para las licencias de terceros y los avisos de los binarios incluidos.
