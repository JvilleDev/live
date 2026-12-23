# Google Play: Live Remote

## Antes de subir

1. Crear la clave de subida (una sola vez; guarda el archivo y la contraseña, fuera de git):

   ```bash
   keytool -genkeypair -v -keystore ~/.android/live-upload.jks -alias upload -keyalg RSA -keysize 2048 -validity 10000
   ```

2. Crear `keystore.properties` en la raíz del repo (ignorado por git):

   ```properties
   storeFile=/Users/johann/.android/live-upload.jks
   storePassword=...
   keyAlias=upload
   keyPassword=...
   ```

3. `./gradlew bundlePlayRelease` deja el AAB en `app/build/outputs/bundle/playRelease/`.
4. Cada subida necesita un `versionCode` mayor.

## Ficha (en-US)

**Nombre** (máx. 30): `Live Remote`

**Descripción corta** (máx. 80): `Control your Live streaming studio on Windows from your Android phone.`

**Descripción completa**:

> Live Remote is the phone remote for Live, a free streaming studio for Windows.
>
> • Switch scenes and studio mode
> • Mute audio channels and adjust their levels
> • Start and stop the stream and recording
> • Watch a preview of your program and your PC and stream stats
> • Read and moderate your Twitch chat
>
> Requires Live running on a Windows PC on the same network (or connected by USB). Get it at https://www.jville.dev
>
> No ads, no accounts, no analytics. The app talks only to your own PC.

## Ficha (es-419)

**Descripción corta**: `Controla tu estudio de streaming Live en Windows desde tu teléfono.`

**Descripción completa**:

> Live Remote es el control remoto de Live, un estudio de streaming gratuito para Windows.
>
> • Cambia de escena y usa el modo estudio
> • Silencia canales de audio y ajusta su volumen
> • Inicia y detiene el directo y la grabación
> • Mira la vista previa y las estadísticas del PC y del directo
> • Lee y modera tu chat de Twitch
>
> Necesita Live abierto en un PC con Windows en la misma red (o por cable USB). Descárgalo en https://www.jville.dev
>
> Sin anuncios, sin cuentas y sin analítica. La app solo se comunica con tu PC.

## Gráficos

- Icono: [graphics/icon-512.png](graphics/icon-512.png).
- Gráfico destacado: [graphics/feature-1024x500.png](graphics/feature-1024x500.png).
- Capturas: `graphics/phone-1-scenes.png` a `phone-4-stats.png` (1080×2160).
- Video para el revisor: `graphics/reviewer-demo.mp4` (subir a YouTube como no listado y poner el enlace abajo).

## Contenido de la app

- **Política de privacidad**: `https://www.jville.dev/live/privacidad` (publicar antes de enviar).
- **Anuncios**: no.
- **Seguridad de los datos**: no recopila ni comparte datos; solo se comunica con el PC del usuario.
- **Público objetivo**: 18 años o más.
- **Clasificación**: responder el cuestionario indicando que muestra el chat de Twitch (contenido de otros usuarios, con moderación).
- **Acceso a la app** (instrucciones para el revisor, falta el enlace del video):

  > Live Remote is a remote control: it needs the free Windows app "Live" (https://github.com/JvilleDev/live/releases/latest) on a PC in the same network. In Live, enable Settings → General → Remote control → Allow on this network. Open Live Remote, tap the PC, check the codes match and accept on the PC. No account or password is needed. Demo video: <enlace>

## Publicaciones para conseguir testers (borradores)

Crear primero un grupo de Google, añadirlo como testers de la prueba cerrada y compartir el enlace del grupo y el de aceptación.

**Intercambio de testers**:

> **[Closed test] Live Remote — control your streaming PC from your phone (I test back)**
> I need testers to stay opted in for 14 days. I'll test your app too: leave your links in the comments.
> 1. Join the group: <enlace del grupo>
> 2. Opt in: <enlace de aceptación>
> 3. Install, and keep it installed for 14 days.

**Usuarios reales (streamers)**:

> I built Live, a free streaming studio for Windows, and an Android remote for it: scenes, audio, chat moderation and preview from your phone. I'm looking for testers for the Google Play closed test. If you stream on Twitch from Windows, I'd love your feedback: <enlace del grupo>
