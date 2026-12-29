//! The launcher's and the settings menu's own words in the game's other languages.
//!
//! Every line of text the look draws, measures or wraps goes through [`Words::say`]: in English it
//! is left as it is, and in French or Spanish it is looked up in [`WORDS`], whole, or else as a
//! text with a value or two in it (a template such as `"{} fps"`, whose values are looked up in
//! turn, so a device or setting named in a sentence is said in the language too). What the table
//! does not have stays English: names (of songs, devices, upscalers, headsets), paths, and what
//! only a log or a file holds. The words are the port's own, not the game's: the game's message
//! text never comes into the repository. The game's message font has every letter they use.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use sb4_settings::Language;

/// The words in their languages: (English, French, Spanish). A `{...}` is a value put in where
/// the English has it; a translation has as many, in the same order.
pub const WORDS: &[(&str, &str, &str)] = &[
    // Pages, tabs and the buttons at the foot.
    ("Display", "Affichage", "Pantalla"),
    ("Graphics", "Graphismes", "Gráficos"),
    ("Audio", "Audio", "Audio"),
    ("Controls", "Commandes", "Controles"),
    ("Game", "Jeu", "Juego"),
    ("VR", "RV", "RV"),
    ("Change", "Changer", "Cambiar"),
    ("Menu", "Menu", "Menú"),
    ("Select", "Choisir", "Elegir"),
    ("Back", "Retour", "Atrás"),
    ("Move", "Déplacer", "Mover"),
    ("Saved", "Enregistré", "Guardado"),
    ("Reset This Page", "Réinitialiser cette page", "Restablecer esta página"),
    ("Done", "Terminé", "Listo"),
    ("Resume", "Reprendre", "Continuar"),
    ("Restart Game", "Redémarrer le jeu", "Reiniciar el juego"),
    ("Quit Game", "Quitter le jeu", "Salir del juego"),
    ("On", "Oui", "Sí"),
    ("Off", "Non", "No"),
    ("OK", "OK", "Aceptar"),
    ("Press...", "Appuyez...", "Pulsa..."),
    ("Auto", "Auto", "Auto"),
    ("Automatic", "Automatique", "Automático"),
    ("Custom", "Personnalisé", "Propio"),
    ("Clear", "Effacer", "Borrar"),
    ("Browse", "Parcourir", "Examinar"),
    // Host Co-op.
    ("Stars", "Étoiles", "Estrellas"),
    ("Shared", "Partagées", "Compartidas"),
    ("Race", "Course", "Carrera"),
    ("Bumping", "Collisions", "Choques"),
    ("Bounce", "Rebond", "Rebote"),
    ("Push", "Poussée", "Empujón"),
    // VR.
    ("VR theater", "Cinéma RV", "Cine RV"),
    ("VR mode", "Mode RV", "Modo RV"),
    (
        "Plays in your headset, as the VR view below shows it.",
        "Se joue dans votre casque, comme l'indique la Vue RV ci-dessous.",
        "Se juega en tu visor, como indica la Vista RV de abajo.",
    ),
    ("VR view", "Vue RV", "Vista RV"),
    (
        "Theater: the game on a big screen in a room of its own. Immersive: the game's world all round you, from its own camera, which your head looks round in. First person: from Mario's own eyes.",
        "Cinéma : le jeu sur un grand écran, dans une salle à lui. Immersive : le monde du jeu tout autour de vous, vu de sa propre caméra, où vous regardez en tournant la tête. Première personne : par les yeux de Mario.",
        "Cine: el juego en una pantalla grande, en una sala propia. Inmersiva: el mundo del juego a tu alrededor, desde su propia cámara, y miras girando la cabeza. Primera persona: desde los ojos de Mario.",
    ),
    ("Place", "Lieu", "Lugar"),
    (
        "You sit in the world map's own scenery, moving with its own animations.",
        "Vous êtes assis dans le décor de la carte du monde, avec ses propres animations.",
        "Te sientas en el paisaje del mapa del mundo, con sus propias animaciones.",
    ),
    ("Screen", "Écran", "Pantalla"),
    ("Width", "Largeur", "Anchura"),
    ("{v:.1} m  ({fills:.0}° of your view)", "{v:.1} m  ({fills:.0}° de la vue)", "{v:.1} m  ({fills:.0}° de la vista)"),
    ("Distance", "Distance", "Distancia"),
    ("{v:.2} m away", "à {v:.2} m", "a {v:.2} m"),
    ("Curve", "Courbure", "Curvatura"),
    ("Position", "Position", "Posición"),
    ("Recenter", "Recentrer", "Recentrar"),
    (
        "Puts the screen in front of where you are looking. In the game, hold both grips for a second.",
        "Place l'écran devant votre regard. En jeu, maintenez les deux gâchettes latérales une seconde.",
        "Pone la pantalla delante de donde miras. En el juego, mantén los dos gatillos laterales un segundo.",
    ),
    ("Headset", "Casque", "Visor"),
    ("Resolution per eye", "Résolution par œil", "Resolución por ojo"),
    (
        "Auto follows the size the runtime recommends per eye: SteamVR's resolution setting, or Meta Link's.",
        "Auto suit la taille recommandée par œil : le réglage de résolution de SteamVR ou de Meta Link.",
        "Auto sigue el tamaño recomendado por ojo: el ajuste de resolución de SteamVR o de Meta Link.",
    ),
    ("The screen is now in front of where you are looking.", "L'écran est maintenant devant votre regard.", "La pantalla está ahora delante de donde miras."),
    (
        "Recentering works while the game is running in VR.",
        "Le recentrage fonctionne pendant que le jeu tourne en RV.",
        "El recentrado funciona mientras el juego se ejecuta en RV.",
    ),
    ("Flat", "Plat", "Plana"),
    ("Slight", "Légère", "Ligera"),
    ("Curved", "Courbe", "Curva"),
    ("Strong", "Forte", "Fuerte"),
    ("Around you", "Tout autour", "A tu alrededor"),
    ("World 1", "Monde 1", "Mundo 1"),
    ("World 2", "Monde 2", "Mundo 2"),
    ("World 3", "Monde 3", "Mundo 3"),
    ("World 4", "Monde 4", "Mundo 4"),
    ("World 5", "Monde 5", "Mundo 5"),
    ("World 6", "Monde 6", "Mundo 6"),
    ("World S", "Monde S", "Mundo S"),
    ("Starship Mario", "Vaisseau Mario", "Nave Mario"),
    // Game page.
    ("Window", "Fenêtre", "Ventana"),
    ("In the background", "En arrière-plan", "En segundo plano"),
    (
        "The game goes on, with its sound, while another window is in use.",
        "Le jeu continue, avec le son, pendant qu'une autre fenêtre est utilisée.",
        "El juego sigue, con sonido, mientras se usa otra ventana.",
    ),
    (
        "The game holds still while another window is in use.",
        "Le jeu s'arrête pendant qu'une autre fenêtre est utilisée.",
        "El juego se detiene mientras se usa otra ventana.",
    ),
    (
        "The game goes on without its sound while another window is in use.",
        "Le jeu continue, sans le son, pendant qu'une autre fenêtre est utilisée.",
        "El juego sigue, sin sonido, mientras se usa otra ventana.",
    ),
    ("Language", "Langue", "Idioma"),
    ("Game language", "Langue du jeu", "Idioma del juego"),
    (
        "The language changes the next time the game starts.",
        "La langue change au prochain démarrage du jeu.",
        "El idioma cambia la próxima vez que se inicie el juego.",
    ),
    ("Text", "Texte", "Texto"),
    ("Text speed", "Vitesse du texte", "Velocidad del texto"),
    ("How fast the words appear when someone talks.", "La vitesse d'affichage des mots quand quelqu'un parle.", "Lo rápido que aparecen las palabras cuando alguien habla."),
    ("Discord", "Discord", "Discord"),
    ("Discord status", "Statut Discord", "Estado de Discord"),
    (
        "Your Discord shows the level you are in, your stars and your lives, while the game runs.",
        "Votre Discord affiche le niveau où vous êtes, vos étoiles et vos vies, pendant que le jeu tourne.",
        "Tu Discord muestra el nivel en el que estás, tus estrellas y tus vidas mientras el juego está en marcha.",
    ),
    (
        "This build has no Discord application yet, so nothing is shown on Discord.",
        "Cette version n'a pas encore d'application Discord : rien n'est affiché sur Discord.",
        "Esta versión aún no tiene aplicación de Discord, así que no se muestra nada en Discord.",
    ),
    ("Fast-forward", "Avance rapide", "Avance rápido"),
    ("Speed", "Vitesse", "Velocidad"),
    (
        "Held, the game runs that much faster: through cutscenes, text and anything else.",
        "Maintenu, le jeu va d'autant plus vite : cinématiques, texte et tout le reste.",
        "Mientras se mantiene, el juego va así de rápido: escenas, texto y todo lo demás.",
    ),
    (
        "In a headset, hold the left controller's stick down.",
        "Dans un casque, maintenez le stick de la manette gauche enfoncé.",
        "Con un visor, mantén pulsado el stick del mando izquierdo.",
    ),
    ("Hold on the keyboard", "Maintenir au clavier", "Mantener en el teclado"),
    ("Hold on the gamepad", "Maintenir sur la manette", "Mantener en el mando"),
    ("Not bound", "Non attribué", "Sin asignar"),
    ("Normal", "Normale", "Normal"),
    ("Fast", "Rapide", "Rápida"),
    // Upscalers and frame generation.
    (
        "While DLSS is on, NVIDIA's driver updater runs at each start and contacts NVIDIA.",
        "Avec DLSS, l'outil de mise à jour de NVIDIA s'exécute à chaque démarrage et contacte NVIDIA.",
        "Con DLSS, el actualizador de NVIDIA se ejecuta en cada inicio y contacta con NVIDIA.",
    ),
    (
        "While DLSS is on, NVIDIA's driver updater runs at each start; it contacts NVIDIA where the system's NGX configuration allows it.",
        "Avec DLSS, l'outil de mise à jour de NVIDIA s'exécute à chaque démarrage ; il contacte NVIDIA là où la configuration NGX du système le permet.",
        "Con DLSS, el actualizador de NVIDIA se ejecuta en cada inicio; contacta con NVIDIA donde la configuración NGX del sistema lo permite.",
    ),
    (
        "Needs NVIDIA's kit (`sb4 build --dlss` fetches it) and an NVIDIA RTX card: drawn without it.",
        "Nécessite le kit de NVIDIA (`sb4 build --dlss` le télécharge) et une carte NVIDIA RTX : dessiné sans.",
        "Necesita el kit de NVIDIA (`sb4 build --dlss` lo descarga) y una tarjeta NVIDIA RTX: se dibuja sin él.",
    ),
    (
        "XeSS's kit is a Windows program: here the game is drawn without it.",
        "Le kit de XeSS est un programme Windows : ici, le jeu est rendu sans.",
        "El kit de XeSS es un programa de Windows: aquí el juego se dibuja sin él.",
    ),
    (
        "Needs NVIDIA's kit (`sb4 build --dlss` fetches it) and an NVIDIA RTX card: shown without it.",
        "Nécessite le kit de NVIDIA (`sb4 build --dlss` le télécharge) et une carte NVIDIA RTX : affiché sans.",
        "Necesita el kit de NVIDIA (`sb4 build --dlss` lo descarga) y una tarjeta NVIDIA RTX: se muestra sin él.",
    ),
    (
        "Its kit was not fetched (`sb4 build --fsr` fetches it): shown without it.",
        "Son kit n'a pas été téléchargé (`sb4 build --fsr` le télécharge) : affiché sans.",
        "Su kit no se ha descargado (`sb4 build --fsr` lo descarga): se muestra sin él.",
    ),
    (
        "XeSS's and DLSS's kits are Windows programs: here the game is drawn without them.",
        "Les kits de XeSS et de DLSS sont des programmes Windows : ici, le jeu est rendu sans eux.",
        "Los kits de XeSS y de DLSS son programas de Windows: aquí el juego se dibuja sin ellos.",
    ),
    (
        "FSR here is the game's own version of AMD's upscaler (AMD's source, MIT licence): nothing to download. AMD's own program, where it is fetched, is used instead.",
        "Ici, FSR est la version du jeu de la mise à l'échelle d'AMD (source d'AMD, licence MIT) : rien à télécharger. Le programme d'AMD, là où il est téléchargé, est utilisé à la place.",
        "Aquí, FSR es la versión propia del juego del escalador de AMD (código de AMD, licencia MIT): nada que descargar. El programa de AMD, donde se ha descargado, se usa en su lugar.",
    ),
    (
        "FSR here is the game's own version of AMD's upscaler (AMD's source, MIT licence): nothing to download.",
        "Ici, FSR est la version du jeu de la mise à l'échelle d'AMD (source d'AMD, licence MIT) : rien à télécharger.",
        "Aquí, FSR es la versión propia del juego del escalador de AMD (código de AMD, licencia MIT): nada que descargar.",
    ),
    (
        "FSR here is the game's own version of AMD's upscaler (AMD's source, MIT licence): nothing to download. On a Mac, Apple MetalFX is much faster.",
        "Ici, FSR est la version du jeu de la mise à l'échelle d'AMD (source d'AMD, licence MIT) : rien à télécharger. Sur un Mac, Apple MetalFX est bien plus rapide.",
        "Aquí, FSR es la versión propia del juego del escalador de AMD (código de AMD, licencia MIT): nada que descargar. En un Mac, Apple MetalFX es mucho más rápido.",
    ),
    (
        "FSR 4 is AMD's neural network upscaler: several times the work of FSR 3.1 for the graphics card. Radeon RX 6000 and newer.",
        "FSR 4 est le réseau de neurones d'AMD : plusieurs fois le travail de FSR 3.1 pour la carte graphique. Radeon RX 6000 et plus récentes.",
        "FSR 4 es la red neuronal de AMD: varias veces el trabajo de FSR 3.1 para la tarjeta gráfica. Radeon RX 6000 y posteriores.",
    ),
    (
        "This graphics card or its driver has no FSR 4 (it needs a Radeon RX 6000 or newer): FSR 3.1 runs in its place.",
        "Cette carte graphique ou son pilote n'a pas FSR 4 (il faut une Radeon RX 6000 ou plus récente) : FSR 3.1 tourne à la place.",
        "Esta tarjeta gráfica o su controlador no tiene FSR 4 (necesita una Radeon RX 6000 o posterior): FSR 3.1 funciona en su lugar.",
    ),
    (
        "FSR 4 needs AMD's kit (`sb4 build --fsr` fetches it, on Windows) and a Radeon RX 6000 or newer: FSR 3.1 runs in its place.",
        "FSR 4 nécessite le kit d'AMD (`sb4 build --fsr` le télécharge, sous Windows) et une Radeon RX 6000 ou plus récente : FSR 3.1 tourne à la place.",
        "FSR 4 necesita el kit de AMD (`sb4 build --fsr` lo descarga, en Windows) y una Radeon RX 6000 o posterior: FSR 3.1 funciona en su lugar.",
    ),
    (
        "MetalFX needs a MoltenVK that hands over its Metal objects (VK_EXT_metal_objects): drawn without it.",
        "MetalFX a besoin d'un MoltenVK qui fournit ses objets Metal (VK_EXT_metal_objects) : rendu sans.",
        "MetalFX necesita un MoltenVK que entregue sus objetos Metal (VK_EXT_metal_objects): se dibuja sin él.",
    ),
    (
        "MetalFX is Apple's, part of macOS: here the game is drawn without it.",
        "MetalFX est d'Apple et fait partie de macOS : ici, le jeu est rendu sans.",
        "MetalFX es de Apple y forma parte de macOS: aquí el juego se dibuja sin él.",
    ),
    (
        "This graphics card cannot run the game's own FSR (it cannot write 16-bit images from compute shaders): drawn without it.",
        "Cette carte graphique ne peut pas exécuter le FSR du jeu (elle ne sait pas écrire d'images 16 bits depuis des shaders de calcul) : rendu sans.",
        "Esta tarjeta gráfica no puede ejecutar el FSR propio del juego (no sabe escribir imágenes de 16 bits desde shaders de cálculo): se dibuja sin él.",
    ),
    (
        "Frame generation's kits are Windows programs: here the game is shown without it.",
        "Les kits de génération d'images sont des programmes Windows : ici, le jeu est affiché sans.",
        "Los kits de generación de fotogramas son programas de Windows: aquí el juego se muestra sin ella.",
    ),
    (
        "The upscaler's kit is not there, so neither is frame generation: shown without it.",
        "Le kit de mise à l'échelle manque, donc la génération d'images aussi : affiché sans.",
        "Falta el kit del escalador, así que también la generación de fotogramas: se muestra sin ella.",
    ),
    (
        "Needs an upscaler: it makes its pictures from what the upscaler is given.",
        "Nécessite une mise à l'échelle : ses images viennent de ce qu'elle reçoit.",
        "Necesita un escalador: crea sus imágenes a partir de lo que recibe el escalador.",
    ),
    (
        "DLSS frame generation works with the DLSS upscaler: shown without it.",
        "La génération d'images DLSS fonctionne avec la mise à l'échelle DLSS : affiché sans.",
        "La generación de fotogramas DLSS funciona con el escalador DLSS: se muestra sin ella.",
    ),
    (
        "FSR frame generation works with the FSR 3.1, FSR 4 or XeSS upscaler: shown without it.",
        "La génération d'images FSR fonctionne avec la mise à l'échelle FSR 3.1, FSR 4 ou XeSS : affiché sans.",
        "La generación de fotogramas FSR funciona con el escalador FSR 3.1, FSR 4 o XeSS: se muestra sin ella.",
    ),
    (
        "Makes a picture between each two the game draws, so the screen shows twice as many (NVIDIA RTX 40 cards and newer). Frame interpolation is off with it, and Reflex on.",
        "Crée une image entre chaque paire que dessine le jeu : l'écran en montre deux fois plus (cartes NVIDIA RTX 40 et plus récentes). L'interpolation est alors désactivée, et Reflex activé.",
        "Crea una imagen entre cada dos que dibuja el juego: la pantalla muestra el doble (tarjetas NVIDIA RTX 40 y posteriores). La interpolación se desactiva con ella, y Reflex se activa.",
    ),
    (
        "Makes a picture between each two the game draws, so the screen shows twice as many. Frame interpolation is off with it.",
        "Crée une image entre chaque paire que dessine le jeu : l'écran en montre deux fois plus. L'interpolation est alors désactivée.",
        "Crea una imagen entre cada dos que dibuja el juego: la pantalla muestra el doble. La interpolación se desactiva con ella.",
    ),
    // Bindings.
    (
        "F2, F3 and F4 are the game's own keys: choose another",
        "F2, F3 et F4 sont des touches du jeu : choisissez-en une autre",
        "F2, F3 y F4 son teclas del juego: elige otra",
    ),
    (
        "That was the fast-forward key: fast-forward is now unbound on the keyboard",
        "C'était la touche d'avance rapide : l'avance rapide n'a plus de touche au clavier",
        "Era la tecla de avance rápido: el avance rápido ya no tiene tecla en el teclado",
    ),
    (
        "That was the fast-forward button: fast-forward is now unbound on the gamepad",
        "C'était le bouton d'avance rapide : l'avance rapide n'a plus de bouton sur la manette",
        "Era el botón de avance rápido: el avance rápido ya no tiene botón en el mando",
    ),
    ("That was one of {}'s inputs: it keeps its other one", "C'était une des commandes de « {} » : elle garde l'autre", "Era uno de los controles de «{}»: conserva el otro"),
    ("That was {}'s input: {} is now unbound", "C'était la commande de « {} » : « {} » n'en a plus", "Era el control de «{}»: «{}» queda sin asignar"),
    (
        "That is {}'s input: choose another, or free it on the Controls page",
        "C'est la commande de « {} » : choisissez-en une autre, ou libérez-la dans la page Commandes",
        "Es el control de «{}»: elige otro, o libéralo en la página Controles",
    ),
    ("Press a key or a mouse button", "Appuyez sur une touche ou un bouton de la souris", "Pulsa una tecla o un botón del ratón"),
    ("Cancels by itself in {left} s", "Annulation automatique dans {left} s", "Se cancela solo en {left} s"),
    ("Press a button, or push a stick or trigger", "Appuyez sur un bouton, ou poussez un stick ou une gâchette", "Pulsa un botón, o mueve un stick o un gatillo"),
    (
        "Cancels by itself in {left} s, or click anywhere",
        "Annulation automatique dans {left} s, ou cliquez n'importe où",
        "Se cancela solo en {left} s, o haz clic en cualquier sitio",
    ),
    (
        "Cancels by itself in {left} s, or tap anywhere",
        "Annulation automatique dans {left} s, ou touchez l'écran",
        "Se cancela solo en {left} s, o toca la pantalla",
    ),
    ("Binding: Fast-forward", "Attribution : Avance rapide", "Asignación: Avance rápido"),
    ("Binding: {}", "Attribution : {}", "Asignación: {}"),
    ("Bindings", "Attributions", "Asignaciones"),
    (
        "Each action takes two inputs on each device: either one does it.",
        "Chaque action a deux commandes par appareil : l'une ou l'autre suffit.",
        "Cada acción admite dos controles en cada dispositivo: cualquiera de los dos sirve.",
    ),
    (
        "Choose one, then press the key or button to use. Right-click one to clear it.",
        "Choisissez-en une, puis appuyez sur la touche ou le bouton voulu. Clic droit pour l'effacer.",
        "Elige uno y pulsa la tecla o el botón que quieras. Clic derecho para borrarlo.",
    ),
    (
        "Each action takes two inputs: either one does it.",
        "Chaque action a deux commandes : l'une ou l'autre suffit.",
        "Cada acción admite dos controles: cualquiera de los dos sirve.",
    ),
    (
        "Choose one, then press the button to use. Hold a finger on one to clear it.",
        "Choisissez-en une, puis appuyez sur le bouton voulu. Gardez le doigt dessus pour l'effacer.",
        "Elige uno y pulsa el botón que quieras. Mantén el dedo encima para borrarlo.",
    ),
    ("Gamepad ({})", "Manette ({})", "Mando ({})"),
    ("Action", "Action", "Acción"),
    ("Keyboard and mouse", "Clavier et souris", "Teclado y ratón"),
    ("keyboard and mouse", "clavier et souris", "teclado y ratón"),
    ("Nothing on the {device} does: {}", "Rien sur {device} ne fait : {}", "Nada en {device} hace: {}"),
    ("Swap A and B", "Inverser A et B", "Intercambiar A y B"),
    ("Reset Keyboard and Mouse", "Réinitialiser clavier et souris", "Restablecer teclado y ratón"),
    ("Reset Gamepad", "Réinitialiser la manette", "Restablecer el mando"),
    ("Gamepad", "Manette", "Mando"),
    ("Keyboard", "Clavier", "Teclado"),
    ("No gamepad connected", "Aucune manette connectée", "No hay ningún mando conectado"),
    ("Left stick", "Stick gauche", "Stick izquierdo"),
    ("Right stick", "Stick droit", "Stick derecho"),
    // Display.
    ("Window mode", "Mode de fenêtre", "Modo de ventana"),
    (
        "The window mode changes the next time the game starts.",
        "Le mode de fenêtre change au prochain démarrage du jeu.",
        "El modo de ventana cambia la próxima vez que se inicie el juego.",
    ),
    ("Monitor", "Moniteur", "Monitor"),
    ("{} x {}  (desktop)", "{} x {}  (bureau)", "{} x {}  (escritorio)"),
    ("Window width", "Largeur de fenêtre", "Ancho de ventana"),
    ("Window height", "Hauteur de fenêtre", "Alto de ventana"),
    ("Picture", "Image", "Imagen"),
    ("Aspect ratio", "Format d'image", "Relación de aspecto"),
    ("Screen mode", "Mode d'écran", "Modo de pantalla"),
    ("Window size", "Taille de la fenêtre", "Tamaño de la ventana"),
    ("Other size", "Autre taille", "Otro tamaño"),
    ("Ratio", "Rapport", "Proporción"),
    ("Other", "Autre", "Otro"),
    ("Frames a second", "Images par seconde", "Imágenes por segundo"),
    ("Colour depth", "Profondeur de couleur", "Profundidad de color"),
    ("Resolution and smoothing", "Résolution et lissage", "Resolución y suavizado"),
    ("Render resolution", "Résolution de rendu", "Resolución de renderizado"),
    ("Your own", "Au choix", "A tu gusto"),
    ("Your own size", "Taille au choix", "Tamaño a tu gusto"),
    ("{} x {}  (desktop), at the desktop's rate", "{} x {}  (bureau), à la fréquence du bureau", "{} x {}  (escritorio), a la frecuencia del escritorio"),
    ("{} x {}, at the desktop's rate", "{} x {}, à la fréquence du bureau", "{} x {}, a la frecuencia del escritorio"),
    ("{} x {}  at {} Hz", "{} x {}  à {} Hz", "{} x {}  a {} Hz"),
    ("The window covers the whole monitor: {} x {}.", "La fenêtre couvre tout l'écran : {} x {}.", "La ventana cubre todo el monitor: {} x {}."),
    ("{}  {}%  ({} x {})", "{}  {} %  ({} x {})", "{}  {}%  ({} x {})"),
    ("Drawn at {} x {}, shown at {} x {}.", "Dessiné en {} x {}, affiché en {} x {}.", "Dibujado a {} x {}, mostrado a {} x {}."),
    (
        "The game is drawn smaller and the upscaler builds the window's picture from it and the ones before. It is the anti-aliasing too.",
        "Le jeu est dessiné plus petit et la mise à l'échelle construit l'image de la fenêtre à partir de celle-ci et des précédentes. Elle fait aussi l'anticrénelage.",
        "El juego se dibuja más pequeño y el escalador construye la imagen de la ventana a partir de ella y de las anteriores. También hace de antialiasing.",
    ),
    (
        "Above 100% the game is drawn larger than the window and shrunk to it: finer, and slower.",
        "Au-delà de 100 %, le jeu est dessiné plus grand que la fenêtre puis réduit : plus fin, et plus lent.",
        "Por encima del 100%, el juego se dibuja más grande que la ventana y se reduce a ella: más fino, y más lento.",
    ),
    (
        "The aspect ratio changes the next time the game starts.",
        "Le format d'image change au prochain démarrage du jeu.",
        "La relación de aspecto cambia la próxima vez que se inicie el juego.",
    ),
    ("HUD placement", "Position du HUD", "Posición del HUD"),
    ("HDR", "HDR", "HDR"),
    ("Light the game adds to light is shown brighter than white.", "La lumière que le jeu ajoute à la lumière est plus vive que le blanc.", "La luz que el juego suma a la luz se muestra más brillante que el blanco."),
    ("The picture is shown as an ordinary screen shows it.", "L'image est affichée comme sur un écran ordinaire.", "La imagen se muestra como en una pantalla normal."),
    ("HDR changes the next time the game starts.", "Le HDR change au prochain démarrage du jeu.", "El HDR cambia la próxima vez que se inicie el juego."),
    ("Glow strength", "Force des lueurs", "Brillo"),
    (
        "Glows, sparkles and flames in the 3D scenes: 100% is as the game draws them.",
        "Lueurs, étincelles et flammes des scènes 3D : 100 % est tel que le jeu les dessine.",
        "Brillos, destellos y llamas en las escenas 3D: 100 % es como el juego los dibuja.",
    ),
    ("Calibration", "Calibrage", "Calibración"),
    ("Calibrate HDR", "Calibrer le HDR", "Calibrar el HDR"),
    (
        "The test pictures can be shown once the game has started with HDR on.",
        "Les mires s'affichent une fois le jeu lancé avec le HDR activé.",
        "Las imágenes de prueba se muestran cuando el juego se inicia con el HDR activado.",
    ),
    ("8-bit: the console's picture, as it always was.", "8 bits : l'image de la console, comme toujours.", "8 bits: la imagen de la consola, como siempre."),
    (
        "10-bit: drawn finer, so skies and glows shade without steps.",
        "10 bits : plus fin, les ciels et les lueurs se dégradent sans paliers.",
        "10 bits: más fino, los cielos y brillos se degradan sin escalones.",
    ),
    (
        "The colour depth changes the next time the game starts.",
        "La profondeur de couleur change au prochain démarrage du jeu.",
        "La profundidad de color cambia la próxima vez que se inicie el juego.",
    ),
    ("Preview", "Aperçu", "Vista previa"),
    ("{} x {} screen, {:.2}:1 picture", "Écran {} x {}, image {:.2}:1", "Pantalla {} x {}, imagen {:.2}:1"),
    ("{} x {} screen, {:.2}:1 picture fills the screen", "Écran {} x {}, l'image {:.2}:1 remplit l'écran", "Pantalla de {} x {}, la imagen {:.2}:1 llena la pantalla"),
    ("{} x {} screen, {:.2}:1 picture, bars above and below", "Écran {} x {}, image {:.2}:1, bandes en haut et en bas", "Pantalla {} x {}, imagen {:.2}:1, franjas arriba y abajo"),
    ("{} x {} screen, {:.2}:1 picture, bars at the sides", "Écran {} x {}, image {:.2}:1, bandes sur les côtés", "Pantalla {} x {}, imagen {:.2}:1, franjas a los lados"),
    ("HUD stays inside the centre 16:9 area", "Le HUD reste dans la zone 16:9 du centre", "El HUD se queda en la zona 16:9 central"),
    ("HUD is anchored to the picture's edges", "Le HUD suit les bords de l'image", "El HUD se ancla a los bordes de la imagen"),
    ("Windowed", "Fenêtré", "En ventana"),
    ("Borderless", "Sans bordure", "Sin bordes"),
    ("Fullscreen", "Plein écran", "Pantalla completa"),
    ("Centered 16:9", "16:9 centré", "16:9 centrado"),
    ("Screen edges", "Bords de l'écran", "Bordes de la pantalla"),
    // Frame rate.
    ("Frame rate", "Images par seconde", "Fotogramas por segundo"),
    ("Frame rate cap", "Limite d'IPS", "Límite de FPS"),
    ("{} fps", "{} ips", "{} fps"),
    ("VSync", "Synchro verticale", "Sincronización vertical"),
    (
        "A frame for every second refresh of the screen: half its rate, evenly.",
        "Une image tous les deux rafraîchissements : la moitié de la fréquence, régulièrement.",
        "Un fotograma cada dos actualizaciones de la pantalla: la mitad de su frecuencia, de forma regular.",
    ),
    ("Frame interpolation", "Interpolation d'images", "Interpolación de fotogramas"),
    (
        "For more than 60 FPS, turn on frame interpolation or frame generation.",
        "Pour dépasser 60 IPS, activez l’interpolation ou la génération d’images.",
        "Para superar los 60 FPS, activa la interpolación o la generación de fotogramas.",
    ),
    (
        "The game ticks 60 times a second; interpolation draws the frames in between.",
        "Le jeu avance 60 fois par seconde ; l'interpolation dessine les images intermédiaires.",
        "El juego avanza 60 veces por segundo; la interpolación dibuja los fotogramas intermedios.",
    ),
    ("Low latency (Reflex)", "Faible latence (Reflex)", "Baja latencia (Reflex)"),
    ("Low latency", "Faible latence", "Baja latencia"),
    (
        "AMD Anti-Lag: the driver starts each frame just in time for the graphics card, so what you do shows sooner.",
        "AMD Anti-Lag : le pilote commence chaque image juste à temps pour la carte graphique, ce que vous faites s'affiche plus tôt.",
        "AMD Anti-Lag: el controlador empieza cada fotograma justo a tiempo para la tarjeta gráfica, así lo que haces se ve antes.",
    ),
    (
        "Keeps the fewest frames queued and starts each just in time for the screen, so what you do shows sooner. With VSync off, one frame at most is kept ahead. It needs a MoltenVK that can wait for a present, as recent ones can.",
        "Garde le moins d'images possible en attente et commence chacune juste à temps pour l'écran : ce que vous faites s'affiche plus tôt. Sans synchro verticale, une image au plus d'avance. Il faut un MoltenVK capable d'attendre une présentation, comme les versions récentes.",
        "Mantiene en cola el menor número de fotogramas y empieza cada uno justo a tiempo para la pantalla: lo que haces se ve antes. Sin sincronización vertical, se adelanta un fotograma como mucho. Necesita un MoltenVK que pueda esperar a una presentación, como los recientes.",
    ),
    (
        "NVIDIA Reflex: frames start just in time for the graphics card, so none wait in a queue.",
        "NVIDIA Reflex : les images commencent juste à temps pour la carte graphique, aucune n'attend.",
        "NVIDIA Reflex: los fotogramas empiezan justo a tiempo para la tarjeta gráfica, ninguno espera en cola.",
    ),
    ("FPS counter", "Compteur d'IPS", "Contador de FPS"),
    (
        "Dev adds frame times, 1% lows, a graph, and CPU, GPU and memory use. F3 switches in game.",
        "Dev ajoute les temps d'image, les 1 % les plus bas, un graphique et l'usage CPU, GPU et mémoire. F3 change en jeu.",
        "Dev añade tiempos de fotograma, el 1 % más bajo, una gráfica y el uso de CPU, GPU y memoria. F3 cambia en el juego.",
    ),
    (
        "Dev adds frame times, 1% lows, a graph, and CPU, GPU and memory use.",
        "Dev ajoute les temps d'image, les 1 % les plus bas, un graphique et l'usage CPU, GPU et mémoire.",
        "Dev añade tiempos de fotograma, el 1 % más bajo, una gráfica y el uso de CPU, GPU y memoria.",
    ),
    (
        "There is no HD texture pack here: the launcher's Graphics settings say how one comes.",
        "Il n'y a pas de pack de textures HD ici : les réglages Graphismes du lanceur disent comment en avoir un.",
        "Aquí no hay paquete de texturas HD: los ajustes de Gráficos del lanzador dicen cómo conseguirlo.",
    ),
    (
        "For gamepads that sense how they are turned, or have a touchpad. The pointer follows the gamepad while it points; clicking the right stick brings it back to the middle. Tilting steers the Star Ball and Fluzzard, level as the gamepad is held when each starts.",
        "Pour les manettes qui sentent leurs mouvements ou ont un pavé tactile. Le pointeur suit la manette quand elle pointe ; un clic du stick droit le ramène au centre. L'inclinaison dirige la Boule étoile et Fluzzard, à plat comme la manette est tenue au départ.",
        "Para mandos que notan cómo se giran o tienen panel táctil. El puntero sigue al mando mientras apunta; pulsar el stick derecho lo devuelve al centro. Al inclinarlo se dirigen la Bola estelar y Fluzzard, nivelados según se sujeta el mando al empezar.",
    ),
    ("Uncapped", "Sans limite", "Sin límite"),
    ("Monitor refresh", "Fréquence du moniteur", "Frecuencia del monitor"),
    ("Half rate", "Demi-fréquence", "Mitad de frecuencia"),
    ("Dev", "Dev", "Dev"),
    ("On + Boost", "Activé + Boost", "Sí + Boost"),
    // Quality.
    ("Quality", "Qualité", "Calidad"),
    ("Preset", "Préréglage", "Preajuste"),
    (
        "Sets the resolution, anti-aliasing, filtering and HD textures below together.",
        "Règle ensemble la résolution, l'anticrénelage, le filtrage et les textures HD ci-dessous.",
        "Ajusta a la vez la resolución, el antialiasing, el filtrado y las texturas HD de abajo.",
    ),
    ("Upscaler", "Mise à l'échelle", "Escalador"),
    ("FSR's Linux library is not there: drawn without it.", "La bibliothèque Linux de FSR est absente : dessiné sans.", "La biblioteca de Linux de FSR no está: se dibuja sin ella."),
    (
        "Its kit was not fetched (`sb4 build --fsr` fetches it): drawn without it.",
        "Son kit n'a pas été téléchargé (`sb4 build --fsr` le télécharge) : dessiné sans.",
        "Su kit no se ha descargado (`sb4 build --fsr` lo descarga): se dibuja sin él.",
    ),
    (
        "Its kit was not fetched (`sb4 build --xess` fetches it): drawn without it.",
        "Son kit n'a pas été téléchargé (`sb4 build --xess` le télécharge) : dessiné sans.",
        "Su kit no se ha descargado (`sb4 build --xess` lo descarga): se dibuja sin él.",
    ),
    (
        "Its kit was not fetched (`sb4 build --dlss` fetches it): drawn without it.",
        "Son kit n'a pas été téléchargé (`sb4 build --dlss` le télécharge) : dessiné sans.",
        "Su kit no se ha descargado (`sb4 build --dlss` lo descarga): se dibuja sin él.",
    ),
    (
        "Draws the game smaller and builds the picture from it and the ones before.",
        "Dessine le jeu plus petit et construit l'image à partir de celle-ci et des précédentes.",
        "Dibuja el juego más pequeño y forma la imagen a partir de él y de las anteriores.",
    ),
    (
        "The upscaler changes the next time the game starts.",
        "La mise à l'échelle change au prochain démarrage du jeu.",
        "El escalador cambia la próxima vez que se inicie el juego.",
    ),
    ("Frame generation", "Génération d'images", "Generación de fotogramas"),
    (
        "Frame generation changes the next time the game starts.",
        "La génération d'images change au prochain démarrage du jeu.",
        "La generación de fotogramas cambia la próxima vez que se inicie el juego.",
    ),
    ("Anti-aliasing (MSAA)", "Anticrénelage (MSAA)", "Antialiasing (MSAA)"),
    (
        "Anti-aliasing changes the next time the game starts.",
        "L'anticrénelage change au prochain démarrage du jeu.",
        "El antialiasing cambia la próxima vez que se inicie el juego.",
    ),
    ("Sharpening", "Netteté", "Nitidez"),
    ("Side-by-side 3D", "3D côte à côte", "3D en paralelo"),
    ("Green sky for chroma key", "Ciel vert pour incrustation", "Cielo verde para croma"),
    ("3D TV needs 8-bit SDR. Turn off upscaling, sharpening, frame generation, VR and path tracing.",
        "La TV 3D exige le SDR 8 bits. Coupe la mise à l’échelle, la netteté, la génération d’images, la VR et le tracé de chemins.",
        "La TV 3D requiere SDR de 8 bits. Desactiva el reescalado, la nitidez, la generación de fotogramas, la RV y el trazado de trayectorias."),
    ("Console line blending", "Fusion des lignes de la console", "Fusión de líneas de la consola"),
    (
        "Blends each line with the one above, as the console's own picture is: softer.",
        "Fusionne chaque ligne avec celle du dessus, comme l'image de la console : plus doux.",
        "Mezcla cada línea con la de arriba, como la imagen de la consola: más suave.",
    ),
    ("Anisotropic filtering", "Filtrage anisotrope", "Filtrado anisótropo"),
    ("Texture filtering", "Filtrage des textures", "Filtrado de texturas"),
    ("Game default", "Comme le jeu", "Como el juego"),
    ("Linear", "Linéaire", "Lineal"),
    ("Native", "Native", "Nativa"),
    ("Ultra performance", "Ultra performance", "Ultra rendimiento"),
    ("Performance", "Performance", "Fluido"),
    ("Balanced", "Équilibré", "Mixto"),
    ("Ultra", "Ultra", "Ultra"),
    ("Low power", "Économie d’énergie", "Bajo consumo"),
    // HD textures and texture packs.
    ("HD textures", "Textures HD", "Texturas HD"),
    (
        "The HD texture pack is not built yet: `sb4 build --hd` makes it.",
        "Le pack de textures HD n'est pas encore construit : `sb4 build --hd` le crée.",
        "El paquete de texturas HD aún no está creado: `sb4 build --hd` lo crea.",
    ),
    (
        "The game's textures, upscaled 4x per side from your own game files.",
        "Les textures du jeu, agrandies 4x par côté à partir de vos propres fichiers de jeu.",
        "Las texturas del juego, ampliadas 4x por lado a partir de tus propios archivos del juego.",
    ),
    ("The game's own textures, as the console shows them.", "Les textures du jeu, comme la console les affiche.", "Las texturas del juego, como las muestra la consola."),
    ("HD textures come on the next time the game starts.", "Les textures HD s'activent au prochain démarrage du jeu.", "Las texturas HD se activan la próxima vez que se inicie el juego."),
    // Looking after the HD texture pack: its rows, buttons and questions.
    ("HD pack", "Pack HD", "Paquete HD"),
    ("Remove", "Retirer", "Quitar"),
    ("Install", "Installer", "Instalar"),
    ("Rebuild", "Reconstruire", "Rehacer"),
    ("Continue", "Continuer", "Continuar"),
    // Adding the textures of one more version of the game to the pack.
    ("Add Textures", "Ajouter les textures", "Añadir texturas"),
    ("Add textures", "À compléter", "Por completar"),
    ("Add the textures of this version?", "Ajouter les textures de cette version ?", "¿Añadir las texturas de esta versión?"),
    (
        "The pack lacks {} textures of the version for {}: Add Textures makes them.",
        "Il manque {} textures au pack pour la version pour {} : Ajouter les textures les construit.",
        "Al paquete le faltan {} texturas de la versión para {}: Añadir texturas las crea.",
    ),
    (
        "The pack was not made for the version for {}: Add Textures makes the textures it has of its own.",
        "Le pack n'a pas été construit pour la version pour {} : Ajouter les textures construit celles qui lui sont propres.",
        "El paquete no se creó para la versión para {}: Añadir texturas crea las que son propias de ella.",
    ),
    (
        "Adding them takes about {}, and about {} of room on the drive. The models are on the drive already.",
        "Les ajouter prend environ {}, et environ {} d'espace sur le disque. Les modèles sont déjà sur le disque.",
        "Añadirlas lleva unos {}, y unos {} de espacio en el disco. Los modelos ya están en el disco.",
    ),
    (
        "Adding them takes about {}, about {} of room on the drive, and it downloads {} models ({}).",
        "Les ajouter prend environ {}, environ {} d'espace sur le disque, et télécharge {} modèles ({}).",
        "Añadirlas lleva unos {}, unos {} de espacio en el disco, y descarga {} modelos ({}).",
    ),
    (
        "It makes copies, from your own game files, of the textures of the version for {} that the pack has none of, and adds them to the pack.",
        "Il construit, à partir de vos fichiers de jeu, des copies des textures de la version pour {} dont le pack n'a aucune, et les ajoute au pack.",
        "Crea, a partir de tus archivos del juego, copias de las texturas de la versión para {} que el paquete aún no tiene, y las añade al paquete.",
    ),
    (
        "The textures that are in the pack stay as they are. A game that is running shows the new ones when it is started again.",
        "Les textures du pack restent telles quelles. Un jeu en cours montre les nouvelles quand il est relancé.",
        "Las texturas del paquete se quedan como están. Un juego en marcha muestra las nuevas cuando se vuelve a iniciar.",
    ),
    (
        "{} textures of the version for {} were added to the HD texture pack, in {}.",
        "{} textures de la version pour {} ont été ajoutées au pack de textures HD, en {}.",
        "Se añadieron {} texturas de la versión para {} al paquete de texturas HD, en {}.",
    ),
    (
        "The textures of the version for {} were added to the HD texture pack, in {}.",
        "Les textures de la version pour {} ont été ajoutées au pack de textures HD, en {}.",
        "Se añadieron las texturas de la versión para {} al paquete de texturas HD, en {}.",
    ),
    (
        "The game is running: it shows these textures only when it is started again.",
        "Le jeu tourne : il ne montrera ces textures qu'à son prochain démarrage.",
        "El juego está en marcha: solo mostrará estas texturas cuando se vuelva a iniciar.",
    ),
    (
        "The build goes on while you use the launcher, and adds to the pack in use. Stop ends it, and started again it goes on where it stopped; closing the launcher stops it too.",
        "La construction continue pendant que vous utilisez le lanceur, et complète le pack utilisé. Arrêter l'interrompt, et relancée, elle reprend où elle s'est arrêtée ; fermer le lanceur l'arrête aussi.",
        "La creación sigue mientras usas el lanzador, y completa el paquete en uso. Detener la interrumpe, y al volver a empezar sigue donde se detuvo; cerrar el lanzador también la detiene.",
    ),
    (
        "Waiting for the game to end, then the textures are added: it uses the same graphics card.",
        "En attente de la fin du jeu, puis les textures sont ajoutées : il utilise la même carte graphique.",
        "Esperando a que termine el juego; luego se añaden las texturas: usa la misma tarjeta gráfica.",
    ),
    ("Stop", "Arrêter", "Detener"),
    ("Build Now", "Lancer", "Empezar ya"),
    ("Uninstall", "Désinstaller", "Desinstalar"),
    ("HD Pack", "Pack HD", "Paquete HD"),
    ("HD Texture Pack", "Textures HD", "Texturas HD"),
    ("What an update builds", "Ce que construit une mise à jour", "Lo que crea una actualización"),
    ("Not installed", "Non installé", "Sin instalar"),
    ("Older", "Ancien", "Antiguo"),
    ("Not finished", "Non terminé", "Sin terminar"),
    ("Building", "En cours", "Creando"),
    ("Waiting", "En attente", "En espera"),
    ("HD texture pack not installed. Install makes it from your own game files.", "Pack de textures HD non installé. Installer le construit à partir de vos fichiers de jeu.", "Paquete de texturas HD sin instalar. Instalar lo crea a partir de tus archivos del juego."),
    ("HD texture pack installed: {} textures, {}.", "Pack de textures HD installé : {} textures, {}.", "Paquete de texturas HD instalado: {} texturas, {}."),
    (
        "HD texture pack installed: {} textures, {}. It was made with an older recipe: Rebuild brings it up to date, and this one stays in use until the new one is whole.",
        "Pack de textures HD installé : {} textures, {}. Il a été construit avec une ancienne recette : Reconstruire le met à jour, et celui-ci reste utilisé jusqu'à ce que le nouveau soit complet.",
        "Paquete de texturas HD instalado: {} texturas, {}. Se creó con una receta anterior: Rehacer lo actualiza, y este sigue en uso hasta que el nuevo esté completo.",
    ),
    (
        "A new one is not finished: {} of {} textures made. Continue goes on where it stopped; the pack in use stays until it is whole.",
        "Un nouveau n'est pas terminé : {} textures sur {}. Continuer reprend où il s'est arrêté ; le pack utilisé reste en place jusqu'à ce qu'il soit complet.",
        "Uno nuevo no está terminado: {} texturas de {}. Continuar sigue donde se detuvo; el paquete en uso se mantiene hasta que esté completo.",
    ),
    (
        "A new one is not finished: {} made so far. Continue goes on where it stopped; the pack in use stays until it is whole.",
        "Un nouveau n'est pas terminé : {} déjà construits. Continuer reprend où il s'est arrêté ; le pack utilisé reste en place jusqu'à ce qu'il soit complet.",
        "Uno nuevo no está terminado: {} creados hasta ahora. Continuar sigue donde se detuvo; el paquete en uso se mantiene hasta que esté completo.",
    ),
    (
        "Not finished: {} of {} textures made. Continue goes on where it stopped.",
        "Non terminé : {} textures sur {}. Continuer reprend où il s'est arrêté.",
        "Sin terminar: {} texturas de {}. Continuar sigue donde se detuvo.",
    ),
    (
        "Not finished: {} made so far. Continue goes on where it stopped.",
        "Non terminé : {} déjà construits. Continuer reprend où il s'est arrêté.",
        "Sin terminar: {} creados hasta ahora. Continuar sigue donde se detuvo.",
    ),
    (
        "A pack left by an older version is in the way: it is made again from the start.",
        "Un pack laissé par une ancienne version gêne : il est reconstruit depuis le début.",
        "Un paquete dejado por una versión anterior estorba: se rehace desde el principio.",
    ),
    (
        "Making it takes {}, and about {} of room on the drive. The models are on the drive already.",
        "La construction prend {}, et environ {} d'espace sur le disque. Les modèles sont déjà sur le disque.",
        "Crearlo lleva {}, y unos {} de espacio en el disco. Los modelos ya están en el disco.",
    ),
    (
        "Making it takes {}, about {} of room on the drive, and it downloads {} models ({}).",
        "La construction prend {}, environ {} d'espace sur le disque, et télécharge {} modèles ({}).",
        "Crearlo lleva {}, unos {} de espacio en el disco, y descarga {} modelos ({}).",
    ),
    (
        "about 50 minutes on a fast graphics card and possibly hours on Steam Deck",
        "environ 50 minutes sur une carte graphique rapide et parfois plusieurs heures sur Steam Deck",
        "unos 50 minutos con una tarjeta gráfica rápida y hasta varias horas en Steam Deck",
    ),
    ("Stopping...", "Arrêt en cours...", "Deteniendo..."),
    (
        "The build goes on while you use the launcher. Stop ends it, and Continue goes on where it stopped; closing the launcher stops it too. The pack in use stays until the new one is whole.",
        "La construction continue pendant que vous utilisez le lanceur. Arrêter l'interrompt, et Continuer reprend où elle s'est arrêtée ; fermer le lanceur l'arrête aussi. Le pack utilisé reste en place jusqu'à ce que le nouveau soit complet.",
        "La creación sigue mientras usas el lanzador. Detener la interrumpe y Continuar sigue donde se detuvo; cerrar el lanzador también la detiene. El paquete en uso se mantiene hasta que el nuevo esté completo.",
    ),
    (
        "The game is running: it uses the same graphics card as the build, so both slow down. Stop the build, or close the game.",
        "Le jeu tourne : il utilise la même carte graphique que la construction, donc les deux ralentissent. Arrêtez la construction, ou fermez le jeu.",
        "El juego está en marcha: usa la misma tarjeta gráfica que la creación, así que ambos van más lentos. Detén la creación o cierra el juego.",
    ),
    (
        "The build is paused while the game runs: both use the same graphics card, and the game's frames come first. It goes on by itself when the game ends, and keeps what it made.",
        "La construction est en pause pendant que le jeu tourne : les deux utilisent la même carte graphique, et les images du jeu passent avant. Elle reprend toute seule à la fin du jeu, et garde ce qu'elle a fait.",
        "La creación está en pausa mientras el juego está en marcha: ambos usan la misma tarjeta gráfica, y los fotogramas del juego van primero. Sigue sola cuando el juego termine y conserva lo que ya hizo.",
    ),
    (
        "Waiting for the game to end, then the installation starts: it uses the same graphics card.",
        "En attente de la fin du jeu, puis l'installation démarre : elle utilise la même carte graphique.",
        "Esperando a que termine el juego; luego empieza la instalación: usa la misma tarjeta gráfica.",
    ),
    (
        "Waiting for the game to end, then the rebuild starts: it uses the same graphics card.",
        "En attente de la fin du jeu, puis la reconstruction démarre : elle utilise la même carte graphique.",
        "Esperando a que termine el juego; luego empieza la reconstrucción: usa la misma tarjeta gráfica.",
    ),
    (
        "Waiting for the game to end, then the build goes on: it uses the same graphics card.",
        "En attente de la fin du jeu, puis la construction reprend : elle utilise la même carte graphique.",
        "Esperando a que termine el juego; luego sigue la creación: usa la misma tarjeta gráfica.",
    ),
    ("Removing the pack...", "Suppression du pack...", "Quitando el paquete..."),
    ("The HD texture pack is made: {} textures, in {}.", "Le pack de textures HD est construit : {} textures, en {}.", "El paquete de texturas HD está creado: {} texturas, en {}."),
    ("The HD texture pack is made: in {}.", "Le pack de textures HD est construit : en {}.", "El paquete de texturas HD está creado: en {}."),
    (
        "The build was stopped. Continue goes on where it stopped.",
        "La construction a été arrêtée. Continuer la reprend où elle s'est arrêtée.",
        "La creación se detuvo. Continuar sigue donde se detuvo.",
    ),
    (
        "HD texture pack removed: {} freed. The game and the launcher use the game's own textures.",
        "Pack de textures HD supprimé : {} libérés. Le jeu et le lanceur utilisent les textures du jeu.",
        "Paquete de texturas HD quitado: {} liberados. El juego y el lanzador usan las texturas del propio juego.",
    ),
    (
        "HD texture pack removed: {} freed. The game and the launcher use the game's own textures. {} files are in use by a program and go with the next removal or build.",
        "Pack de textures HD supprimé : {} libérés. Le jeu et le lanceur utilisent les textures du jeu. {} fichiers sont utilisés par un programme et partiront à la prochaine suppression ou construction.",
        "Paquete de texturas HD quitado: {} liberados. El juego y el lanzador usan las texturas del propio juego. {} archivos los usa un programa y se irán con la próxima eliminación o creación.",
    ),
    ("Could not keep the choice in {}: {e}", "Impossible de garder le choix dans {} : {e}", "No se ha podido guardar la elección en {}: {e}"),
    (
        "This copy has no source to make the pack with: `sb4 build --hd` in a copy with the source makes it.",
        "Cette copie n'a pas le code source pour construire le pack : `sb4 build --hd`, dans une copie qui l'a, le construit.",
        "Esta copia no tiene el código fuente para crear el paquete: `sb4 build --hd`, en una copia que lo tenga, lo crea.",
    ),
    (
        "An update is being installed: it makes the HD texture pack itself, if it is on.",
        "Une mise à jour est en cours d'installation : elle construit elle-même le pack de textures HD, s'il est activé.",
        "Se está instalando una actualización: ella misma crea el paquete de texturas HD, si está activado.",
    ),
    (
        "There is not enough room on the drive: {} GB free, and making the pack needs about {} GB. Free some space and try again.",
        "Il n'y a pas assez de place sur le disque : {} Go libres, et la construction du pack demande environ {} Go. Libérez de l'espace et réessayez.",
        "No hay espacio suficiente en el disco: {} GB libres, y crear el paquete necesita unos {} GB. Libera espacio e inténtalo de nuevo.",
    ),
    (
        "There is not enough room on the drive. Free some space and try again.",
        "Il n'y a pas assez de place sur le disque. Libérez de l'espace et réessayez.",
        "No hay espacio suficiente en el disco. Libera espacio e inténtalo de nuevo.",
    ),
    (
        "Another build of the HD texture pack is at work. Wait until it is done, or stop it, and try again.",
        "Une autre construction du pack de textures HD est en cours. Attendez qu'elle finisse, ou arrêtez-la, puis réessayez.",
        "Otra creación del paquete de texturas HD está en marcha. Espera a que termine, o deténla, e inténtalo de nuevo.",
    ),
    (
        "The new HD texture pack is finished but cannot take the place of the old one while the game has its files open. Close the game and press Continue: it puts the new one in place without making anything again.",
        "Le nouveau pack de textures HD est terminé mais ne peut pas remplacer l'ancien tant que le jeu a ses fichiers ouverts. Fermez le jeu et appuyez sur Continuer : il met le nouveau en place sans rien reconstruire.",
        "El nuevo paquete de texturas HD está terminado pero no puede ocupar el lugar del anterior mientras el juego tenga sus archivos abiertos. Cierra el juego y pulsa Continuar: pone el nuevo en su sitio sin rehacer nada.",
    ),
    (
        "No game files were found in the extracted game folder. Choose it again on the Game Files screen.",
        "Aucun fichier de jeu n'a été trouvé dans le dossier de jeu extrait. Choisissez-le de nouveau sur l'écran Fichiers du jeu.",
        "No se encontraron archivos del juego en la carpeta del juego extraído. Elígela de nuevo en la pantalla Archivos del juego.",
    ),
    (
        "Something could not be downloaded: check the network connection and try again. What was downloaded is kept.",
        "Un téléchargement a échoué : vérifiez la connexion réseau et réessayez. Ce qui a été téléchargé est conservé.",
        "No se pudo descargar algo: comprueba la conexión de red e inténtalo de nuevo. Lo descargado se conserva.",
    ),
    (
        "A downloaded model did not match its checksum, so it was not used. Try again; if it happens again, the model's page may have changed.",
        "Un modèle téléchargé ne correspondait pas à sa somme de contrôle, il n'a donc pas été utilisé. Réessayez ; si cela se reproduit, la page du modèle a peut-être changé.",
        "Un modelo descargado no coincidía con su suma de comprobación, así que no se usó. Inténtalo de nuevo; si vuelve a pasar, la página del modelo puede haber cambiado.",
    ),
    (
        "The C++ build tools are missing: install the Visual Studio Build Tools with its \"Desktop development with C++\" part, then try again.",
        "Les outils de compilation C++ manquent : installez les Visual Studio Build Tools avec leur partie « Desktop development with C++ », puis réessayez.",
        "Faltan las herramientas de compilación de C++: instala las Visual Studio Build Tools con su parte «Desktop development with C++» y vuelve a intentarlo.",
    ),
    (
        "The system's C compiler is missing, which building needs: install your system's build tools (on Debian or Ubuntu, the build-essential package), then try again.",
        "Le compilateur C du système manque, ce dont la construction a besoin : installez les outils de compilation de votre système (sous Debian ou Ubuntu, le paquet build-essential), puis réessayez.",
        "Falta el compilador de C del sistema, que hace falta para crear: instala las herramientas de compilación de tu sistema (en Debian o Ubuntu, el paquete build-essential) y vuelve a intentarlo.",
    ),
    (
        "A file of the pack builder is in use by another program. Close the programs of this copy that run, then try again.",
        "Un fichier du constructeur de pack est utilisé par un autre programme. Fermez les programmes de cette copie qui tournent, puis réessayez.",
        "Otro programa está usando un archivo del creador del paquete. Cierra los programas de esta copia que estén en marcha e inténtalo de nuevo.",
    ),
    (
        "The graphics card could not be used for the upscaling: it needs Vulkan (Metal on a Mac) and up-to-date drivers. See the log.",
        "La carte graphique n'a pas pu servir à l'agrandissement : il faut Vulkan (Metal sur un Mac) et des pilotes à jour. Voir le journal.",
        "No se pudo usar la tarjeta gráfica para la ampliación: hace falta Vulkan (Metal en un Mac) y controladores al día. Consulta el registro.",
    ),
    ("The pack builder stopped: {}. See the log.", "Le constructeur de pack s'est arrêté : {}. Voir le journal.", "El creador del paquete se detuvo: {}. Consulta el registro."),
    ("The build stopped unexpectedly. See the log.", "La construction s'est arrêtée de façon inattendue. Voir le journal.", "La creación se detuvo de forma inesperada. Consulta el registro."),
    ("Removing the pack stopped unexpectedly.", "La suppression du pack s'est arrêtée de façon inattendue.", "La eliminación del paquete se detuvo de forma inesperada."),
    (
        "Rust (Cargo) was not found, and the pack builder is built with it. Install it from rustup.rs, or run the setup program again, then try again.",
        "Rust (Cargo) est introuvable, et le constructeur de pack est construit avec. Installez-le depuis rustup.rs, ou relancez le programme d'installation, puis réessayez.",
        "No se encuentra Rust (Cargo), con el que se crea el creador del paquete. Instálalo desde rustup.rs, o vuelve a ejecutar el programa de instalación, e inténtalo de nuevo.",
    ),
    (
        "The pack is made from your own game files, so choose your extracted game folder on the Game Files screen first.",
        "Le pack est construit à partir de vos propres fichiers de jeu : choisissez d'abord votre dossier de jeu extrait sur l'écran Fichiers du jeu.",
        "El paquete se crea con tus propios archivos del juego: elige primero tu carpeta del juego extraído en la pantalla Archivos del juego.",
    ),
    ("The pack is made from your own game files. {why}", "Le pack est construit à partir de vos fichiers de jeu. {why}", "El paquete se crea con tus propios archivos del juego. {why}"),
    (
        "The pack is made from your own game files, and the chosen folder has no 'sys' folder. Extract the game again.",
        "Le pack est construit à partir de vos fichiers de jeu, et le dossier choisi n'a pas de dossier 'sys'. Extrayez de nouveau le jeu.",
        "El paquete se crea con tus archivos del juego, y la carpeta elegida no tiene carpeta 'sys'. Vuelve a extraer el juego.",
    ),
    (
        "The HD texture pack is being made on the same graphics card: the game may run slowly.",
        "Le pack de textures HD est en construction sur la même carte graphique : le jeu peut être lent.",
        "El paquete de texturas HD se está creando en la misma tarjeta gráfica: el juego puede ir lento.",
    ),
    ("{} of {} textures, about {} left, {} so far", "{} textures sur {}, encore {} environ, {} écoulées", "{} texturas de {}, quedan unos {}, van {}"),
    ("{} of {} textures, working out the time left, {} so far", "{} textures sur {}, calcul du temps restant, {} écoulées", "{} texturas de {}, calculando el tiempo restante, van {}"),
    ("Downloading the models: {}, {} so far", "Téléchargement des modèles : {}, {} écoulées", "Descargando los modelos: {}, van {}"),
    (
        "Building the pack builder with Cargo (the first time takes a while): {} so far",
        "Construction du constructeur de pack avec Cargo (la première fois, cela prend du temps) : {} écoulées",
        "Creando el creador del paquete con Cargo (la primera vez tarda un rato): van {}",
    ),
    (
        "Starting: reading your game's textures and the models, {} so far",
        "Démarrage : lecture des textures de votre jeu et des modèles, {} écoulées",
        "Empezando: leyendo las texturas de tu juego y los modelos, van {}",
    ),
    ("Install the HD texture pack?", "Installer le pack de textures HD ?", "¿Instalar el paquete de texturas HD?"),
    ("Make the HD texture pack again?", "Reconstruire le pack de textures HD ?", "¿Rehacer el paquete de texturas HD?"),
    ("Finish the HD texture pack?", "Terminer le pack de textures HD ?", "¿Terminar el paquete de texturas HD?"),
    (
        "It upscales every texture of your game on the graphics card, from your own game files.",
        "Il agrandit chaque texture de votre jeu sur la carte graphique, à partir de vos propres fichiers de jeu.",
        "Amplía cada textura de tu juego en la tarjeta gráfica, a partir de tus propios archivos del juego.",
    ),
    (
        "It makes the whole pack again from your own game files. The pack in use stays in use until the new one is whole.",
        "Il reconstruit tout le pack à partir de vos fichiers de jeu. Le pack utilisé reste en place jusqu'à ce que le nouveau soit complet.",
        "Rehace todo el paquete a partir de tus archivos del juego. El paquete en uso sigue en uso hasta que el nuevo esté completo.",
    ),
    ("It goes on where it stopped. {} of {} textures are made.", "Il reprend où il s'est arrêté. {} textures sur {} sont faites.", "Sigue donde se detuvo. Hay {} texturas hechas de {}."),
    ("It goes on where it stopped.", "Il reprend où il s'est arrêté.", "Sigue donde se detuvo."),
    ("You can use the launcher meanwhile.", "Vous pouvez utiliser le lanceur pendant ce temps.", "Puedes usar el lanzador mientras tanto."),
    ("Wait for the Game", "Attendre le jeu", "Esperar al juego"),
    (
        "Making the pack uses the same graphics card as the game, so both would be slow.",
        "Construire le pack utilise la même carte graphique que le jeu, donc les deux seraient lents.",
        "Crear el paquete usa la misma tarjeta gráfica que el juego, así que ambos irían lentos.",
    ),
    (
        "The build can wait until the game has ended, and start by itself then.",
        "La construction peut attendre la fin du jeu, et démarrer d'elle-même alors.",
        "La creación puede esperar a que termine el juego, y empezar sola entonces.",
    ),
    ("Uninstall the HD texture pack?", "Désinstaller le pack de textures HD ?", "¿Desinstalar el paquete de texturas HD?"),
    ("Keep It", "Le garder", "Conservarlo"),
    (
        "It removes the pack ({}) and what is left of an unfinished one.",
        "Il supprime le pack ({}) et ce qui reste d'un pack inachevé.",
        "Quita el paquete ({}) y lo que quede de uno sin terminar.",
    ),
    (
        "The game and the launcher use the game's own textures from then on, also while the game runs, and updates do not make the pack again.",
        "Le jeu et le lanceur utilisent alors les textures du jeu, même pendant que le jeu tourne, et les mises à jour ne reconstruisent pas le pack.",
        "El juego y el lanzador usan entonces las texturas del propio juego, también mientras el juego está en marcha, y las actualizaciones no vuelven a crear el paquete.",
    ),
    (
        "Your own texture pack folder and texture dumps are not touched.",
        "Votre dossier de pack de textures et vos exports de textures ne sont pas touchés.",
        "Tu carpeta de paquete de texturas y tus volcados de texturas no se tocan.",
    ),
    ("Remove the models too?", "Supprimer aussi les modèles ?", "¿Quitar también los modelos?"),
    ("Remove Them", "Les supprimer", "Quitarlos"),
    ("Keep Them", "Les garder", "Conservarlos"),
    (
        "They are {} that were downloaded to make the pack, and nothing else uses them.",
        "Ils font {} et ont été téléchargés pour construire le pack ; rien d'autre ne les utilise.",
        "Ocupan {}, se descargaron para crear el paquete y nada más los usa.",
    ),
    ("Making the pack again downloads them again.", "Reconstruire le pack les télécharge de nouveau.", "Volver a crear el paquete los descarga otra vez."),
    ("Graphics card", "Carte graphique", "Tarjeta gráfica"),
    (
        "The graphics card changes the next time the game starts.",
        "La carte graphique change au prochain démarrage du jeu.",
        "La tarjeta gráfica cambia la próxima vez que se inicie el juego.",
    ),
    ("The game draws with Vulkan on PC.", "Le jeu dessine avec Vulkan sur PC.", "El juego dibuja con Vulkan en PC."),
    ("Lighting", "Éclairage", "Iluminación"),
    ("Textures", "Textures", "Texturas"),
    ("Texture pack", "Pack de textures", "Paquete de texturas"),
    (
        "No folder chosen: a pack made for the Dolphin emulator, as PNG or DDS pictures.",
        "Aucun dossier choisi : un pack fait pour l'émulateur Dolphin, en images PNG ou DDS.",
        "Ninguna carpeta elegida: un paquete hecho para el emulador Dolphin, en imágenes PNG o DDS.",
    ),
    (
        "No folder chosen: the launcher's Graphics settings choose the pack's folder.",
        "Aucun dossier choisi : les réglages Graphismes du lanceur choisissent le dossier du pack.",
        "Ninguna carpeta elegida: los ajustes de Gráficos del lanzador eligen la carpeta del paquete.",
    ),
    ("No tex1_ pictures found in {folder}", "Aucune image tex1_ trouvée dans {folder}", "No se han encontrado imágenes tex1_ en {folder}"),
    ("{count} textures in {folder}", "{count} textures dans {folder}", "{count} texturas en {folder}"),
    ("Pack folder", "Dossier du pack", "Carpeta del paquete"),
    ("Choose Folder", "Choisir un dossier", "Elegir carpeta"),
    ("Read Again", "Relire", "Volver a leer"),
    ("Dump textures", "Extraire les textures", "Volcar texturas"),
    (
        "Each texture the game shows is written once, as a PNG, to {}",
        "Chaque texture affichée par le jeu est écrite une fois, en PNG, dans {}",
        "Cada textura que muestra el juego se escribe una vez, como PNG, en {}",
    ),
    (
        "Writes the game's textures to files, for making a texture pack.",
        "Écrit les textures du jeu dans des fichiers, pour créer un pack de textures.",
        "Escribe las texturas del juego en archivos, para crear un paquete de texturas.",
    ),
    // Audio.
    ("Volume", "Volume", "Volumen"),
    ("Master volume", "Volume général", "Volumen general"),
    ("Music volume", "Volume de la musique", "Volumen de la música"),
    ("Effects volume", "Volume des effets", "Volumen de los efectos"),
    ("Test effects", "Tester les effets", "Probar los efectos"),
    ("Play a Sound", "Jouer un son", "Reproducir un sonido"),
    ("Output", "Sortie", "Salida"),
    ("Output device", "Périphérique de sortie", "Dispositivo de salida"),
    ("System default", "Par défaut du système", "Predeterminado del sistema"),
    ("Speakers", "Haut-parleurs", "Altavoces"),
    ("The speakers change the next time the game starts.", "Les haut-parleurs changent au prochain démarrage du jeu.", "Los altavoces cambian la próxima vez que se inicie el juego."),
    ("Stereo", "Stéréo", "Estéreo"),
    ("Surround", "Surround", "Envolvente"),
    ("Pro Logic II", "Pro Logic II", "Pro Logic II"),
    (
        "Two channels, as the console's stereo setting gives them.",
        "Deux canaux, comme le réglage stéréo de la console.",
        "Dos canales, como el ajuste estéreo de la consola.",
    ),
    (
        "The console's surround: sounds behind you come from the rear speakers of a 5.1 or 7.1 device (folded into the front on a stereo one).",
        "Le surround de la console : les sons derrière vous sortent des haut-parleurs arrière d'un appareil 5.1 ou 7.1 (mêlés à l'avant sur un appareil stéréo).",
        "El envolvente de la consola: los sonidos de detrás salen por los altavoces traseros de un dispositivo 5.1 o 7.1 (mezclados delante en uno estéreo).",
    ),
    (
        "The console's surround in two channels, as Dolby Pro Logic II, for a receiver that decodes it.",
        "Le surround de la console sur deux canaux, en Dolby Pro Logic II, pour un ampli qui le décode.",
        "El envolvente de la consola en dos canales, como Dolby Pro Logic II, para un receptor que lo decodifique.",
    ),
    ("Launcher", "Lanceur", "Lanzador"),
    ("Launcher music", "Musique du lanceur", "Música del lanzador"),
    ("Pick the track on the Music screen.", "Choisissez le morceau dans l'écran Musique.", "Elige la pista en la pantalla Música."),
    // Controls.
    ("Invert stick pointer up and down", "Pointeur au stick inversé", "Puntero del stick invertido"),
    ("Wii Remote speaker", "Haut-parleur de la Wiimote", "Altavoz del mando de Wii"),
    (
        "A Steam Controller plays the sounds of the Wii Remote's speaker from its grips, as the remote did in your hand, instead of from the PC's speakers.",
        "Une manette Steam Controller joue les sons du haut-parleur de la Wiimote dans ses poignées, comme la Wiimote dans votre main, au lieu des haut-parleurs du PC.",
        "Un Steam Controller reproduce los sonidos del altavoz del mando de Wii en sus empuñaduras, como el mando en tu mano, en vez de en los altavoces del PC.",
    ),
    ("Point by turning the gamepad", "Pointer en tournant la manette", "Apuntar girando el mando"),
    ("Shake the gamepad to spin", "Secouer la manette pour tourbillonner", "Agitar el mando para girar"),
    ("Point with the touchpad", "Pointer avec le pavé tactile", "Apuntar con el panel táctil"),
    ("Touch screen", "Écran tactile", "Pantalla táctil"),
    ("On-screen controls", "Commandes à l'écran", "Controles en pantalla"),
    ("Size", "Taille", "Tamaño"),
    ("Opacity", "Opacité", "Opacidad"),
    (
        "They hide while you play on a gamepad, and come back when you touch the screen.",
        "Elles se cachent quand vous jouez à la manette et reviennent quand vous touchez l'écran.",
        "Se ocultan mientras juegas con un mando y vuelven cuando tocas la pantalla.",
    ),
    ("They are always there while you play.", "Elles sont toujours là pendant que vous jouez.", "Siempre están ahí mientras juegas."),
    (
        "Play on a gamepad. Android's Back opens this menu.",
        "Jouez à la manette. Le bouton Retour d'Android ouvre ce menu.",
        "Juega con un mando. El botón Atrás de Android abre este menú.",
    ),
    (
        "The pointer goes where you touch the picture. Tap to shoot a Star Bit or choose in a menu; draw your finger along to pick Star Bits up.",
        "Le pointeur va là où vous touchez l'image. Touchez pour tirer un fragment d'étoile ou choisir dans un menu ; faites glisser le doigt pour ramasser les fragments.",
        "El puntero va a donde tocas la imagen. Toca para disparar un trozo de estrella o elegir en un menú; desliza el dedo para recoger los trozos.",
    ),
    ("Button prompts", "Boutons affichés", "Botones mostrados"),
    ("Show buttons of", "Afficher les boutons de", "Mostrar los botones de"),
    ("Follows what you play on. Now: {}.", "Suit ce sur quoi vous jouez. Actuellement : {}.", "Sigue con lo que juegas. Ahora: {}."),
    ("The game's own Wii Remote and Nunchuk pictures.", "Les images de Wiimote et de Nunchuk du jeu.", "Las imágenes del mando de Wii y el Nunchuk del juego."),
    (
        "A VR headset's hand controllers: the kind in use, else Touch controllers.",
        "Les manettes d'un casque RV : le modèle utilisé, sinon des manettes Touch.",
        "Los mandos de un visor de RV: el modelo en uso, o si no, mandos Touch.",
    ),
    ("Always these, whatever you play on.", "Toujours ceux-ci, quoi que vous utilisiez.", "Siempre estos, juegues con lo que juegues."),
    ("Vibration", "Vibration", "Vibración"),
    ("Strength", "Intensité", "Intensidad"),
    ("Second player", "Deuxième joueur", "Segundo jugador"),
    ("Co-Star Luma", "Luma Co-Star", "Luma Co-Star"),
    (
        "A second player points at the screen and helps Mario: holds enemies still, grabs coins, shoots Star Bits.",
        "Un deuxième joueur pointe l'écran et aide Mario : il immobilise les ennemis, attrape les pièces et tire des fragments d'étoile.",
        "Un segundo jugador apunta a la pantalla y ayuda a Mario: inmoviliza enemigos, recoge monedas y dispara trozos de estrella.",
    ),
    (
        "The mouse points. Left click holds and grabs, right click shoots, middle click spins. Player 1 points with the right stick, or with I, J, K and L.",
        "La souris pointe. Clic gauche : immobiliser et attraper ; clic droit : tirer ; clic du milieu : tourbillonner. Le joueur 1 pointe avec le stick droit, ou avec I, J, K et L.",
        "El ratón apunta. Clic izquierdo: inmovilizar y recoger; clic derecho: disparar; clic central: girar. El jugador 1 apunta con el stick derecho, o con I, J, K y L.",
    ),
    (
        "The second gamepad: a stick points, A or the right trigger holds and grabs, B or the left trigger shoots, X or Y spins.",
        "La deuxième manette : un stick pointe, A ou la gâchette droite immobilise et attrape, B ou la gâchette gauche tire, X ou Y tourbillonne.",
        "El segundo mando: un stick apunta, A o el gatillo derecho inmoviliza y recoge, B o el gatillo izquierdo dispara, X o Y gira.",
    ),
    (
        "The second player wears the headset: the right controller points, its lower button holds and grabs, its trigger shoots, its upper button or a swing spins. Player 1 plays on the computer's screen.",
        "Le deuxième joueur porte le casque : la manette droite pointe, son bouton du bas immobilise et attrape, sa gâchette tire, son bouton du haut ou un coup tourbillonne. Le joueur 1 joue sur l'écran de l'ordinateur.",
        "El segundo jugador lleva el visor: el mando derecho apunta, su botón inferior inmoviliza y recoge, su gatillo dispara, su botón superior o un movimiento gira. El jugador 1 juega en la pantalla del ordenador.",
    ),
    ("Mouse", "Souris", "Ratón"),
    ("Finger", "Doigt", "Dedo"),
    ("Gamepad 2", "Manette 2", "Mando 2"),
    ("Wii Remote 2", "Wiimote 2", "Mando de Wii 2"),
    (
        "The second Wii Remote, as on the console: it points, A holds and grabs, B shoots, a shake spins. Switch on Wii Remote above.",
        "La deuxième Wiimote, comme sur la console : elle pointe, A immobilise et attrape, B tire, une secousse tourbillonne. Activez Wiimote ci-dessus.",
        "El segundo mando de Wii, como en la consola: apunta, A inmoviliza y recoge, B dispara, una sacudida gira. Activa Mando de Wii arriba.",
    ),
    ("Wii Remote", "Wiimote", "Mando de Wii"),
    ("Physical remote speaker", "Haut-parleur de la Wiimote", "Altavoz del mando de Wii"),
    ("Experimental. Switch off to keep remote sounds on the PC.", "Expérimental. Désactive cette option pour garder le son sur le PC.", "Experimental. Desactívalo para oír el sonido en el PC."),
    ("Play with a real Wii Remote", "Jouer avec une vraie Wiimote", "Usar un mando de Wii real"),
    (
        "A Wii Remote paired with this computer plays as on the console: its buttons, its pointer by a sensor bar, its own shakes and tilts, its Nunchuk and its vibration. Pair it over Bluetooth first (hold 1 and 2 on it while the computer looks for it), then press a button on it.",
        "Une Wiimote associée à cet ordinateur se joue comme sur la console : ses boutons, son pointeur grâce à une barre de capteurs, ses propres secousses et inclinaisons, son Nunchuk et sa vibration. Associez-la d'abord en Bluetooth (maintenez 1 et 2 pendant que l'ordinateur la cherche), puis appuyez sur un de ses boutons.",
        "Un mando de Wii emparejado con este ordenador se juega como en la consola: sus botones, su puntero con una barra de sensores, sus propias sacudidas e inclinaciones, su Nunchuk y su vibración. Emparéjalo primero por Bluetooth (mantén 1 y 2 mientras el ordenador lo busca) y luego pulsa uno de sus botones.",
    ),
    ("Wii Remotes cannot be read: {}.", "Les Wiimotes ne peuvent pas être lues : {}.", "No se pueden leer los mandos de Wii: {}."),
    ("Looking for a Wii Remote. Press a button on it.", "Recherche d'une Wiimote. Appuyez sur un de ses boutons.", "Buscando un mando de Wii. Pulsa uno de sus botones."),
    ("Wii Remote connected, battery {} of 4.", "Wiimote connectée, pile à {} sur 4.", "Mando de Wii conectado, pila a {} de 4."),
    ("Wii Remote and Nunchuk connected, battery {} of 4.", "Wiimote et Nunchuk connectés, pile à {} sur 4.", "Mando de Wii y Nunchuk conectados, pila a {} de 4."),
    ("It sees the sensor bar.", "Elle voit la barre de capteurs.", "Ve la barra de sensores."),
    (
        "It does not see the sensor bar. Point it at the bar's lights.",
        "Elle ne voit pas la barre de capteurs. Pointez-la vers les lumières de la barre.",
        "No ve la barra de sensores. Apunta a las luces de la barra.",
    ),
    ("Second Wii Remote connected, battery {} of 4.", "Wiimote 2 connectée, pile à {} sur 4.", "Mando de Wii 2 conectado, pila a {} de 4."),
    ("No second Wii Remote yet. Press a button on it.", "Pas encore de Wiimote 2. Appuyez sur un de ses boutons.", "Aún no hay mando de Wii 2. Pulsa uno de sus botones."),
    ("Sensor bar", "Barre de capteurs", "Barra de sensores"),
    ("Below the screen", "Sous l'écran", "Debajo de la pantalla"),
    ("Above the screen", "Au-dessus de l'écran", "Encima de la pantalla"),
    ("Remote pointer speed", "Vitesse du pointeur de la Wiimote", "Velocidad del puntero Wii"),
    ("VR controllers", "Manettes RV", "Mandos de RV"),
    ("Pointer and sticks", "Pointeur et sticks", "Puntero y sticks"),
    ("Pointer", "Pointeur", "Puntero"),
    ("Stick pointer speed", "Vitesse du pointeur au stick", "Velocidad del puntero"),
    ("Stick deadzone", "Zone morte des sticks", "Zona muerta de los sticks"),
    ("Pointer stick deadzone", "Zone morte du stick pointeur", "Zona muerta del puntero"),
    ("Trigger threshold", "Seuil des gâchettes", "Umbral de los gatillos"),
    ("Motion and touchpad", "Mouvement et pavé tactile", "Movimiento y panel táctil"),
    ("Turning speed", "Vitesse de rotation", "Velocidad de giro"),
    ("Tilt the gamepad to steer", "Incliner la manette pour diriger", "Inclinar el mando para dirigir"),
    (
        "PlayStation, Switch and Steam Controller pads. The pointer follows the gamepad while it points; clicking the right stick brings it back to the middle. Tilting steers the Star Ball and Fluzzard, level as the gamepad is held when each starts. In a headset, turning the right controller steers them the same way.",
        "Manettes PlayStation, Switch et Steam Controller. Le pointeur suit la manette quand elle pointe ; un clic du stick droit le ramène au centre. L'inclinaison dirige la Boule étoile et Fluzzard, à plat comme la manette est tenue au départ. Dans un casque, tourner la manette droite les dirige de même.",
        "Mandos de PlayStation, Switch y Steam Controller. El puntero sigue al mando mientras apunta; al pulsar el stick derecho vuelve al centro. Al inclinarlo se dirigen la Bola estelar y Fluzzard, nivelados según se sujeta el mando al empezar. Con un visor, girar el mando derecho los dirige igual.",
    ),
    ("Xbox", "Xbox", "Xbox"),
    ("PlayStation", "PlayStation", "PlayStation"),
    ("Nintendo Switch", "Nintendo Switch", "Nintendo Switch"),
    // HDR calibration.
    ("Peak brightness", "Luminosité max.", "Brillo máximo"),
    ("{v:.0} nits", "{v:.0} nits", "{v:.0} nits"),
    ("Automatic ({automatic:.0} nits)", "Automatique ({automatic:.0} nits)", "Automático ({automatic:.0} nits)"),
    ("Paper white", "Blanc papier", "Blanco papel"),
    ("Black level", "Niveau de noir", "Nivel de negro"),
    ("Max brightness", "Luminosité max.", "Brillo máximo"),
    ("Midpoint", "Point médian", "Punto medio"),
    ("Highlights", "Hautes lumières", "Luces altas"),
    ("Saturation", "Saturation", "Saturación"),
    ("Shadows", "Ombres", "Sombras"),
    ("As the game", "Comme le jeu", "Como el juego"),
    ("Automatic ({v})", "Automatique ({v})", "Automático ({v})"),
    ("Compare", "Comparer", "Comparar"),
    ("Without HDR", "Sans HDR", "Sin HDR"),
    ("Close", "Fermer", "Cerrar"),
    ("Reset", "Rétablir", "Restaurar"),
    ("Next", "Suivant", "Siguiente"),
    ("Step 1 of 4: Max Brightness", "Étape 1 sur 4 : Luminosité max.", "Paso 1 de 4: Brillo máximo"),
    ("Step 2 of 4: Paper White", "Étape 2 sur 4 : Blanc papier", "Paso 2 de 4: Blanco papel"),
    ("Step 3 of 4: Shadows", "Étape 3 sur 4 : Ombres", "Paso 3 de 4: Sombras"),
    ("Step 4 of 4: The World", "Étape 4 sur 4 : Le monde", "Paso 4 de 4: El mundo"),
    (
        "Windows says: brightest {}, over the whole screen {}, its own windows' white {}.",
        "Selon Windows : au plus {}, sur tout l'écran {}, blanc de ses fenêtres {}.",
        "Según Windows: máximo {}, en toda la pantalla {}, blanco de sus ventanas {}.",
    ),
    (
        "macOS says: the screen shows up to {} times the white of its own windows now.",
        "Selon macOS : l'écran affiche jusqu'à {} fois le blanc de ses fenêtres en ce moment.",
        "Según macOS: la pantalla muestra hasta {} veces el blanco de sus ventanas ahora.",
    ),
    (
        "macOS did not say what this screen can show.",
        "macOS n'a pas dit ce que cet écran peut afficher.",
        "macOS no ha dicho lo que esta pantalla puede mostrar.",
    ),
    (
        "Windows did not say what this screen can show.",
        "Windows n'a pas dit ce que cet écran peut afficher.",
        "Windows no ha dicho lo que esta pantalla puede mostrar.",
    ),
    (
        "Linux does not say what this screen can show.",
        "Linux ne dit pas ce que cet écran peut afficher.",
        "Linux no dice lo que esta pantalla puede mostrar.",
    ),
    (
        "How bright the HUD, menus and text are: the box. With the midpoint automatic, the world's white follows it.",
        "La luminosité de l'interface, des menus et du texte : la case. Avec le point médian automatique, le blanc du monde la suit.",
        "Lo brillantes que son la interfaz, los menús y el texto: el recuadro. Con el punto medio automático, el blanco del mundo lo sigue.",
    ),
    (
        "How bright the HUD, menus and text are: the left box. Automatic is as bright as Windows shows its own windows (the right box). With the midpoint automatic, the world's white follows it.",
        "La luminosité de l'interface, des menus et du texte : la case de gauche. Automatique est aussi lumineux que les fenêtres de Windows (la case de droite). Avec le point médian automatique, le blanc du monde la suit.",
        "Lo brillantes que son la interfaz, los menús y el texto: el recuadro izquierdo. Automático es tan brillante como las ventanas de Windows (el recuadro derecho). Con el punto medio automático, el blanco del mundo lo sigue.",
    ),
    (
        "How bright the HUD, menus and text are: the left box. Automatic is as bright as macOS shows its own windows (the right box). With the midpoint automatic, the world's white follows it.",
        "La luminosité de l'interface, des menus et du texte : la case de gauche. Automatique est aussi lumineux que les fenêtres de macOS (la case de droite). Avec le point médian automatique, le blanc du monde la suit.",
        "Lo brillantes que son la interfaz, los menús y el texto: el recuadro izquierdo. Automático es tan brillante como las ventanas de macOS (el recuadro derecho). Con el punto medio automático, el blanco del mundo lo sigue.",
    ),
    (
        "All five stars should be seen against the black, the first only just. Raise the shadows if some cannot be seen; lower them if the first is plain to see.",
        "Les cinq étoiles doivent se voir sur le noir, la première tout juste. Montez les ombres si certaines ne se voient pas ; baissez-les si la première se voit nettement.",
        "Las cinco estrellas deben verse sobre el negro, la primera apenas. Sube las sombras si alguna no se ve; bájalas si la primera se ve claramente.",
    ),
    (
        "Seen on the game's own picture. The midpoint is how bright the world is (automatic: its white at paper white); highlights raise its brightest colours past white; saturation gives it more colour; glow is the light it adds. Compare shows the picture as without HDR on the left.",
        "Sur l'image du jeu. Le point médian est la luminosité du monde (automatique : son blanc au blanc papier) ; les hautes lumières montent ses couleurs les plus vives au-delà du blanc ; la saturation lui donne plus de couleur ; la lueur est la lumière qu'il ajoute. Comparer montre à gauche l'image sans HDR.",
        "Sobre la imagen del juego. El punto medio es lo brillante que es el mundo (automático: su blanco al blanco papel); las luces altas suben sus colores más vivos por encima del blanco; la saturación le da más color; el brillo es la luz que añade. Comparar muestra a la izquierda la imagen sin HDR.",
    ),
    (
        "How much is seen in the world's darkest places: raise it on a screen that hides them. The calibration has a test for it.",
        "Ce qui se voit dans les endroits les plus sombres du monde : montez-le sur un écran qui les cache. Le calibrage a une mire pour cela.",
        "Lo que se ve en los lugares más oscuros del mundo: súbelo en una pantalla que los oculte. La calibración tiene una prueba para ello.",
    ),
    (
        "The picture is not being shown in HDR: the test pictures are not at their true brightness.",
        "L'image n'est pas affichée en HDR : les mires ne sont pas à leur vraie luminosité.",
        "La imagen no se muestra en HDR: las imágenes de prueba no tienen su brillo real.",
    ),
    ("HDR Calibration", "Calibrage HDR", "Calibración HDR"),
    (
        "Raise it until the star in the bright box cannot be seen, then lower it until it just can.",
        "Montez jusqu'à ne plus voir l'étoile dans la case claire, puis baissez jusqu'à tout juste la voir.",
        "Súbelo hasta que no se vea la estrella del recuadro claro y bájalo hasta que apenas se vea.",
    ),
    (
        "How bright white is: this box. Automatic is as bright as Windows shows its own windows.",
        "La luminosité du blanc : cette case. Automatique est aussi lumineux que les fenêtres de Windows.",
        "Lo brillante que es el blanco: este recuadro. Automático es tan brillante como las ventanas de Windows.",
    ),
    (
        "Set it so that the star in the dark box can only just be seen.",
        "Réglez-le pour que l'étoile de la case sombre soit tout juste visible.",
        "Ajústalo para que la estrella del recuadro oscuro apenas se vea.",
    ),
    // The launcher's screens.
    ("Play", "Jouer", "Jugar"),
    ("Quit", "Quitter", "Salir"),
    ("Game Files", "Fichiers du jeu", "Archivos del juego"),
    ("Settings", "Réglages", "Ajustes"),
    ("Music", "Musique", "Música"),
    ("Check for Updates", "Mises à jour", "Actualizaciones"),
    ("Installed - {}", "Installé - {}", "Instalado - {}"),
    ("Game files needed", "Fichiers du jeu requis", "Se necesitan los archivos del juego"),
    ("{exe} not found", "{exe} introuvable", "No se encuentra {exe}"),
    ("HD textures not built", "Textures HD non construites", "Texturas HD sin crear"),
    ("Reading your game files...", "Lecture de vos fichiers de jeu...", "Leyendo tus archivos del juego..."),
    ("Playing now", "En cours de jeu", "Jugando ahora"),
    ("{title} is running", "{title} est lancé", "{title} está en marcha"),
    ("Show the game", "Afficher le jeu", "Mostrar el juego"),
    ("North America", "Amérique du Nord", "Norteamérica"),
    ("Europe", "Europe", "Europa"),
    ("Japan", "Japon", "Japón"),
    ("Asia", "Asie", "Asia"),
    ("Korea", "Corée", "Corea"),
    ("Unknown region", "Région inconnue", "Región desconocida"),
    ("Game Folder", "Dossier du jeu", "Carpeta del juego"),
    ("Disc Image", "Image disque", "Imagen de disco"),
    ("Common Key", "Clé commune", "Clave común"),
    ("Extract Disc", "Extraire le disque", "Extraer el disco"),
    ("Reload Look", "Recharger l'apparence", "Recargar la apariencia"),
    ("Import Save", "Importer une sauvegarde", "Importar partida"),
    ("Save Options", "Options de sauvegarde", "Opciones de partida"),
    ("Your game", "Votre jeu", "Tu juego"),
    (
        "An extracted game folder, or a disc image to extract one from (with its key file, for a .wbfs or .iso).",
        "Un dossier de jeu extrait, ou une image disque d'où l'extraire (avec son fichier de clé, pour un .wbfs ou un .iso).",
        "Una carpeta del juego extraída, o una imagen de disco de la que extraerla (con su archivo de clave, para un .wbfs o .iso).",
    ),
    ("Game Program", "Programme du jeu", "Programa del juego"),
    ("Mods Folder", "Dossier des mods", "Carpeta de mods"),
    ("Choose the game program", "Choisir le programme du jeu", "Elegir el programa del juego"),
    ("Choose the mods folder", "Choisir le dossier des mods", "Elegir la carpeta de mods"),
    ("Game program not found", "Programme du jeu introuvable", "No se ha encontrado el programa del juego"),
    ("Find the game automatically", "Chercher le jeu automatiquement", "Buscar el juego automáticamente"),
    ("Choose only a program you trust. Saves follow the program.", "Choisis un programme fiable. Les sauvegardes dépendent du programme.", "Elige un programa de confianza. Las partidas dependen del programa."),
    ("The mods folder beside settings.toml", "Le dossier mods à côté de settings.toml", "La carpeta mods junto a settings.toml"),
    ("Existing mods stay where they are.", "Les mods existants restent en place.", "Los mods instalados se quedan donde están."),
    ("Aim around you", "Viser tout autour", "Apuntar alrededor"),
    ("Automatic camera motion", "Mouvement automatique", "Movimiento automático"),
    ("At zero the camera follows your position without automatic turns. Head tracking stays live.",
        "À zéro, la caméra suit ta position sans tourner automatiquement. Le suivi de tête reste actif.",
        "A cero, la cámara sigue tu posición sin giros automáticos. El seguimiento de la cabeza sigue activo."),
    ("Center Pointer", "Centrer curseur", "Centrar puntero"),
    ("Immersive keeps its own world size. A smaller world makes camera movement feel shorter.", "Le mode immersif a sa propre échelle. Réduis-la pour limiter la sensation de déplacement de la caméra.", "El modo inmersivo tiene su propia escala. Redúcela para que los movimientos de cámara parezcan más cortos."),
    ("Extracted game folder", "Dossier de jeu extrait", "Carpeta del juego extraída"),
    ("The folder holding 'files' and 'sys'", "Le dossier contenant 'files' et 'sys'", "La carpeta con 'files' y 'sys'"),
    ("Disc image", "Image disque", "Imagen de disco"),
    ("A .wbfs, .iso, .rvz or .wia of your disc", "Un .wbfs, .iso, .rvz ou .wia de votre disque", "Un .wbfs, .iso, .rvz o .wia de tu disco"),
    ("Common key file", "Fichier de clé commune", "Archivo de clave común"),
    ("The 16-byte key, for a .wbfs or .iso", "La clé de 16 octets, pour un .wbfs ou un .iso", "La clave de 16 bytes, para un .wbfs o .iso"),
    // The Game Files screen of the app on Android, and its first start.
    ("Import Game Bundle", "Importer un pack de jeu", "Importar paquete del juego"),
    ("Stop Importing", "Arrêter l'importation", "Detener la importación"),
    ("Extract Disc Image", "Extraire une image disque", "Extraer imagen de disco"),
    ("Graphics Driver", "Pilote graphique", "Controlador gráfico"),
    ("Graphics driver", "Pilote graphique", "Controlador gráfico"),
    ("Licenses", "Licences", "Licencias"),
    ("Install from a File", "Installer depuis un fichier", "Instalar desde un archivo"),
    ("It is deleted for good.", "Il est supprimé définitivement.", "Se elimina para siempre."),
    ("{} is uninstalled.", "{} est désinstallé.", "{} está desinstalado."),
    ("Your game files are not here yet", "Les fichiers de votre jeu ne sont pas encore là", "Los archivos de tu juego aún no están aquí"),
    (
        "A game bundle is made on your computer from your own disc. It brings the game files, the game program and the HD texture pack. Your disc image has the game files only.",
        "Un pack de jeu se crée sur votre ordinateur à partir de votre propre disque. Il apporte les fichiers du jeu, le programme du jeu et le pack de textures HD. Votre image disque n'a que les fichiers du jeu.",
        "El paquete del juego se crea en tu ordenador a partir de tu propio disco. Trae los archivos del juego, el programa del juego y el paquete de texturas HD. Tu imagen de disco solo tiene los archivos del juego.",
    ),
    ("Ready to play", "Prêt à jouer", "Listo para jugar"),
    (
        "The game program is made on your computer from your own disc. Import the game bundle that has it on the Game Files screen.",
        "Le programme du jeu se crée sur votre ordinateur à partir de votre propre disque. Importez le pack de jeu qui le contient sur l'écran Fichiers du jeu.",
        "El programa del juego se crea en tu ordenador a partir de tu propio disco. Importa el paquete del juego que lo contiene en la pantalla Archivos del juego.",
    ),
    (
        "Your game files are the {} version, and the game program is for the {} version. Import a game bundle made from your disc.",
        "Les fichiers de votre jeu sont de la version {}, et le programme du jeu est pour la version {}. Importez un pack de jeu créé à partir de votre disque.",
        "Los archivos de tu juego son de la versión {}, y el programa del juego es para la versión {}. Importa un paquete del juego creado a partir de tu disco.",
    ),
    ("The HD texture pack is here", "Le pack de textures HD est là", "El paquete de texturas HD está aquí"),
    (
        "Not here: a game bundle brings them, if they were built on your computer",
        "Absentes : un pack de jeu les apporte, si elles ont été créées sur votre ordinateur",
        "No están: las trae un paquete del juego, si se crearon en tu ordenador",
    ),
    ("The device's own", "Celui de l'appareil", "El del dispositivo"),
    ("Choose a driver package...", "Choisir un pilote...", "Elegir un controlador..."),
    (
        "The game draws with {} from its next start.",
        "Le jeu utilisera {} à son prochain démarrage.",
        "El juego usará {} la próxima vez que empiece.",
    ),
    (
        "Qualcomm's own driver for this graphics chip may stop the game at its first pictures. Game Files, Graphics Driver takes another: Mesa's Turnip, as a driver package.",
        "Le pilote propre de Qualcomm pour cette puce graphique peut arrêter le jeu dès ses premières images. Fichiers du jeu, Pilote graphique en accepte un autre : Turnip de Mesa, en paquet de pilote.",
        "El controlador propio de Qualcomm para este chip gráfico puede detener el juego en sus primeras imágenes. Archivos del juego, Controlador gráfico acepta otro: Turnip de Mesa, como paquete de controlador.",
    ),
    ("Play Anyway", "Jouer quand même", "Jugar de todos modos"),
    (
        "The game stopped before its first picture with {}: it draws with the device's own driver from its next start. Game Files, Graphics Driver chooses it again.",
        "Le jeu s'est arrêté avant sa première image avec {} : il utilisera le pilote de l'appareil à son prochain démarrage. Fichiers du jeu, Pilote graphique permet de le choisir à nouveau.",
        "El juego se detuvo antes de su primera imagen con {}: usará el controlador del dispositivo la próxima vez que empiece. Archivos del juego, Controlador gráfico permite elegirlo de nuevo.",
    ),
    (
        "Qualcomm's own driver lost the graphics chip. Game Files, Graphics Driver takes another: Mesa's Turnip, as a driver package.",
        "Le pilote propre de Qualcomm a perdu la puce graphique. Fichiers du jeu, Pilote graphique en accepte un autre : Turnip de Mesa, en paquet de pilote.",
        "El controlador propio de Qualcomm perdió el chip gráfico. Archivos del juego, Controlador gráfico acepta otro: Turnip de Mesa, como paquete de controlador.",
    ),
    ("The app's folder: {}", "Dossier de l'application : {}", "Carpeta de la aplicación: {}"),
    ("Game program needed", "Programme du jeu requis", "Falta el programa del juego"),
    ("Game program for another version", "Programme du jeu d'une autre version", "Programa del juego de otra versión"),
    (
        "Import your game bundle or extract your disc image on the Game Files screen, then press Play again.",
        "Importez votre pack de jeu ou extrayez votre image disque sur l'écran Fichiers du jeu, puis appuyez de nouveau sur Jouer.",
        "Importa tu paquete del juego o extrae tu imagen de disco en la pantalla Archivos del juego y pulsa Jugar otra vez.",
    ),
    ("The game can't start", "Le jeu ne peut pas démarrer", "El juego no puede empezar"),
    (
        "The game program was built for another version of this app: make your game bundle again.",
        "Le programme du jeu a été créé pour une autre version de cette application : recréez votre pack de jeu.",
        "El programa del juego se creó para otra versión de esta aplicación: vuelve a crear tu paquete del juego.",
    ),
    (
        "The game program could not be started here: make your game bundle again.",
        "Le programme du jeu n'a pas pu démarrer ici : recréez votre pack de jeu.",
        "El programa del juego no se ha podido iniciar aquí: vuelve a crear tu paquete del juego.",
    ),
    (
        "The game program is not one for this device: make your game bundle again.",
        "Le programme du jeu n'est pas fait pour cet appareil : recréez votre pack de jeu.",
        "El programa del juego no es para este dispositivo: vuelve a crear tu paquete del juego.",
    ),
    (
        "The game program can't be read: import your game bundle again.",
        "Le programme du jeu est illisible : importez de nouveau votre pack de jeu.",
        "El programa del juego no se puede leer: vuelve a importar tu paquete del juego.",
    ),
    ("Unpacking your game: {} of {} MB", "Décompression de votre jeu : {} sur {} Mo", "Descomprimiendo tu juego: {} de {} MB"),
    ("Checking the game bundle...", "Vérification du pack de jeu...", "Comprobando el paquete del juego..."),
    ("Moving the files into place...", "Mise en place des fichiers...", "Colocando los archivos en su sitio..."),
    ("Removing what was unpacked...", "Suppression de ce qui a été décompressé...", "Borrando lo descomprimido..."),
    ("The file couldn't be read.", "Le fichier n'a pas pu être lu.", "No se ha podido leer el archivo."),
    (
        "It isn't a whole zip file: it may be damaged, or still being copied.",
        "Ce n'est pas un fichier zip complet : il est peut-être endommagé, ou encore en cours de copie.",
        "No es un archivo zip completo: puede estar dañado, o aún se está copiando.",
    ),
    (
        "It is a zip this app can't read. Make the game bundle again.",
        "Cette application ne peut pas lire ce zip. Recréez le pack de jeu.",
        "Esta aplicación no puede leer este zip. Vuelve a crear el paquete del juego.",
    ),
    (
        "It isn't a game bundle. Make one on your computer first.",
        "Ce n'est pas un pack de jeu. Créez-en d'abord un sur votre ordinateur.",
        "No es un paquete del juego. Crea primero uno en tu ordenador.",
    ),
    (
        "The game bundle isn't whole. Make it again.",
        "Le pack de jeu n'est pas complet. Recréez-le.",
        "El paquete del juego no está completo. Vuelve a crearlo.",
    ),
    (
        "The game bundle was made for a newer version of this app: update the app first.",
        "Le pack de jeu a été créé pour une version plus récente de cette application : mettez d'abord l'application à jour.",
        "El paquete del juego se creó para una versión más nueva de esta aplicación: actualiza primero la aplicación.",
    ),
    (
        "The game program in it was built for another version of this app. Make the game bundle again.",
        "Le programme du jeu qu'il contient a été créé pour une autre version de cette application. Recréez le pack de jeu.",
        "El programa del juego que contiene se creó para otra versión de esta aplicación. Vuelve a crear el paquete del juego.",
    ),
    (
        "It isn't a game bundle the app can trust, so nothing was unpacked.",
        "L'application ne peut pas se fier à ce pack de jeu : rien n'a été décompressé.",
        "La aplicación no puede fiarse de este paquete del juego: no se ha descomprimido nada.",
    ),
    (
        "There isn't enough free space for the game: it needs {}, and {} is free.",
        "Il n'y a pas assez d'espace libre pour le jeu : il lui faut {}, et {} sont libres.",
        "No hay bastante espacio libre para el juego: necesita {} y hay {} libres.",
    ),
    (
        "The game bundle is damaged: copy it to this device again.",
        "Le pack de jeu est endommagé : copiez-le de nouveau sur cet appareil.",
        "El paquete del juego está dañado: vuelve a copiarlo a este dispositivo.",
    ),
    (
        "The game program in it can't run on this device. Make the game bundle again.",
        "Le programme du jeu qu'il contient ne peut pas fonctionner sur cet appareil. Recréez le pack de jeu.",
        "El programa del juego que contiene no funciona en este dispositivo. Vuelve a crear el paquete del juego.",
    ),
    (
        "The files couldn't be written. Is the storage full?",
        "Les fichiers n'ont pas pu être écrits. Le stockage est-il plein ?",
        "No se han podido escribir los archivos. ¿Está lleno el almacenamiento?",
    ),
    ("Something went wrong as it was read.", "Un problème est survenu pendant sa lecture.", "Algo ha salido mal al leerlo."),
    (
        "The game stopped answering, and Android closed it.",
        "Le jeu ne répondait plus, et Android l'a fermé.",
        "El juego dejó de responder y Android lo cerró.",
    ),
    (
        "Android closed the game to free memory.",
        "Android a fermé le jeu pour libérer de la mémoire.",
        "Android cerró el juego para liberar memoria.",
    ),
    ("The game crashed", "Le jeu a planté", "El juego ha fallado"),
    ("A game bundle is being imported.", "Un pack de jeu est en cours d'importation.", "Se está importando un paquete del juego."),
    ("The game is being extracted.", "Le jeu est en cours d'extraction.", "Se está extrayendo el juego."),
    (
        "Close the game first: it reads its files while it runs.",
        "Fermez d'abord le jeu : il lit ses fichiers pendant qu'il tourne.",
        "Cierra antes el juego: lee sus archivos mientras funciona.",
    ),
    (
        "Your game files are still being put in place.",
        "Les fichiers de votre jeu sont encore en cours d'installation.",
        "Los archivos de tu juego aún se están colocando.",
    ),
    ("Your game files are in place.", "Les fichiers de votre jeu sont en place.", "Los archivos de tu juego están en su sitio."),
    ("Your game is in place.", "Votre jeu est en place.", "Tu juego está en su sitio."),
    (
        "Your game is in place, with the HD texture pack.",
        "Votre jeu est en place, avec le pack de textures HD.",
        "Tu juego está en su sitio, con el paquete de texturas HD.",
    ),
    (
        "The import was stopped: nothing was changed.",
        "L'importation a été arrêtée : rien n'a changé.",
        "La importación se ha detenido: no ha cambiado nada.",
    ),
    ("The game bundle was not imported", "Le pack de jeu n'a pas été importé", "No se ha importado el paquete del juego"),
    ("This disc image can't be used", "Cette image disque est inutilisable", "Esta imagen de disco no sirve"),
    ("This key file can't be used", "Ce fichier de clé est inutilisable", "Este archivo de clave no sirve"),
    ("This graphics driver can't be used", "Ce pilote graphique est inutilisable", "Este controlador gráfico no sirve"),
    ("This file can't be used", "Ce fichier est inutilisable", "Este archivo no sirve"),
    (
        "It has no meta.json: a graphics driver for this app is a package made for AdrenoTools.",
        "Il n'a pas de meta.json : un pilote graphique pour cette application est un pack fait pour AdrenoTools.",
        "No tiene meta.json: un controlador gráfico para esta aplicación es un paquete hecho para AdrenoTools.",
    ),
    ("Its meta.json can't be read: {}", "Son meta.json est illisible : {}", "Su meta.json no se puede leer: {}"),
    (
        "The library its meta.json names is not in it.",
        "La bibliothèque que nomme son meta.json n'y est pas.",
        "La biblioteca que nombra su meta.json no está dentro.",
    ),
    ("Key file needed", "Fichier de clé requis", "Hace falta el archivo de clave"),
    (
        "This disc image keeps the game encrypted. Choose its key file: 16 bytes, or the same written in 32 hex digits.",
        "Cette image disque garde le jeu chiffré. Choisissez son fichier de clé : 16 octets, ou la même chose écrite en 32 chiffres hexadécimaux.",
        "Esta imagen de disco guarda el juego cifrado. Elige su archivo de clave: 16 bytes, o lo mismo escrito en 32 cifras hexadecimales.",
    ),
    ("Choose Key File", "Choisir la clé", "Elegir clave"),
    ("Send the Report", "Envoyer le rapport", "Enviar el informe"),
    ("The report couldn't be sent on", "Le rapport n'a pas pu être envoyé", "No se ha podido enviar el informe"),
    ("One moment", "Un instant", "Un momento"),
    ("Reading what you picked...", "Lecture de votre choix...", "Leyendo lo que has elegido..."),
    ("Reading your disc image...", "Lecture de votre image disque...", "Leyendo tu imagen de disco..."),
    ("Exported your save.", "Votre sauvegarde a été exportée.", "Partida exportada."),
    (
        "This app plays your own copy of the game, and draws everything on screen from its files.\n\nGame bundle: made on your computer from your own disc. It brings the game files, the game program and the HD texture pack.\nDisc image: the game files only. The game program still has to come in a game bundle.",
        "Cette application joue votre propre copie du jeu, et dessine tout ce qui est à l'écran avec ses fichiers.\n\nPack de jeu : créé sur votre ordinateur à partir de votre propre disque. Il apporte les fichiers du jeu, le programme du jeu et le pack de textures HD.\nImage disque : les fichiers du jeu seulement. Le programme du jeu doit encore venir d'un pack de jeu.",
        "Esta aplicación juega tu propia copia del juego y dibuja todo lo que hay en pantalla con sus archivos.\n\nPaquete del juego: se crea en tu ordenador a partir de tu propio disco. Trae los archivos del juego, el programa del juego y el paquete de texturas HD.\nImagen de disco: solo los archivos del juego. El programa del juego tiene que venir en un paquete del juego.",
    ),
    ("Game bundle", "Pack de jeu", "Paquete del juego"),
    ("Something went wrong", "Un problème est survenu", "Algo ha salido mal"),
    (
        "The game's font and button art could not be read from the game files that are here.",
        "La police et les boutons du jeu n'ont pas pu être lus dans les fichiers du jeu présents.",
        "No se han podido leer la fuente y los botones del juego en los archivos que hay aquí.",
    ),
    // Extracting the game.
    ("Extracting the game from your disc image...", "Extraction du jeu depuis votre image disque...", "Extrayendo el juego de tu imagen de disco..."),
    (
        "Extracting the game from your disc image: {done} of {total} files",
        "Extraction du jeu depuis votre image disque : {done} fichiers sur {total}",
        "Extrayendo el juego de tu imagen de disco: {done} de {total} archivos",
    ),
    ("Into {}", "Vers {}", "En {}"),
    (
        "The game plays from a folder: choose Extract Disc to copy it out of the disc image into one beside the launcher (about 1.3 GB).",
        "Le jeu se lance depuis un dossier : choisissez Extraire le disque pour le copier de l'image disque vers un dossier à côté du lanceur (environ 1,3 Go).",
        "El juego se ejecuta desde una carpeta: elige Extraer el disco para copiarlo de la imagen de disco a una carpeta junto al lanzador (unos 1,3 GB).",
    ),
    ("Read from your game", "Lu depuis votre jeu", "Leído de tu juego"),
    ("Reading fonts, pictures, sounds and music...", "Lecture des polices, images, sons et musiques...", "Leyendo fuentes, imágenes, sonidos y música..."),
    (
        "Everything you see and hear here comes from your game files:",
        "Tout ce que vous voyez et entendez ici vient de vos fichiers de jeu :",
        "Todo lo que ves y oyes aquí sale de tus archivos del juego:",
    ),
    ("Game program", "Programme du jeu", "Programa del juego"),
    ("Ready: {}", "Prêt : {}", "Listo: {}"),
    ("Not built yet. Expected here: {}", "Pas encore construit. Attendu ici : {}", "Aún no está creado. Se espera aquí: {}"),
    ("Settings file: {}", "Fichier des réglages : {}", "Archivo de ajustes: {}"),
    ("No game files there; keeping the look already loaded", "Pas de fichiers de jeu ici ; l'apparence déjà chargée est conservée", "No hay archivos del juego ahí; se mantiene la apariencia ya cargada"),
    ("Loaded the look from your game files", "Apparence chargée depuis vos fichiers de jeu", "Apariencia cargada de tus archivos del juego"),
    (
        "That folder lacks the game's font or button art; keeping the look already loaded",
        "Il manque à ce dossier la police ou les boutons du jeu ; l'apparence déjà chargée est conservée",
        "A esa carpeta le falta la fuente o los botones del juego; se mantiene la apariencia ya cargada",
    ),
    ("That music could not be read from your game files", "Cette musique n'a pas pu être lue dans vos fichiers de jeu", "No se ha podido leer esa música de tus archivos del juego"),
    ("The game stopped", "Le jeu s'est arrêté", "El juego se ha detenido"),
    ("The game is already running.", "Le jeu est déjà lancé.", "El juego ya está en marcha."),
    ("The game is already running, but its window isn't open yet.", "Le jeu est déjà lancé, mais sa fenêtre n'est pas encore ouverte.", "El juego ya está en marcha, pero su ventana aún no se ha abierto."),
    ("Couldn't start the game", "Impossible de lancer le jeu", "No se ha podido iniciar el juego"),
    ("Program: {}", "Programme : {}", "Programa: {}"),
    ("Close the game first, then restart the launcher.", "Fermez d'abord le jeu, puis redémarrez le lanceur.", "Cierra primero el juego y luego reinicia el lanzador."),
    (
        "The game is being extracted: restart the launcher when it is done.",
        "Le jeu est en cours d'extraction : redémarrez le lanceur une fois terminé.",
        "Se está extrayendo el juego: reinicia el lanzador cuando termine.",
    ),
    ("Couldn't restart the launcher", "Impossible de redémarrer le lanceur", "No se ha podido reiniciar el lanzador"),
    ("The game's window isn't open yet.", "La fenêtre du jeu n'est pas encore ouverte.", "La ventana del juego aún no se ha abierto."),
    ("Exit code {code}", "Code de sortie {code}", "Código de salida {code}"),
    ("The game was stopped", "Le jeu a été arrêté", "El juego se ha detenido"),
    ("Crash report: {}", "Rapport de plantage : {}", "Informe de error: {}"),
    ("Full log: {}", "Journal complet : {}", "Registro completo: {}"),
    ("Choose a file", "Choisissez un fichier", "Elige un archivo"),
    ("Pick it in the file window that just opened.", "Choisissez-le dans la fenêtre qui vient de s'ouvrir.", "Elígelo en la ventana de archivos que se acaba de abrir."),
    // Music.
    ("Shuffle", "Aléatoire", "Aleatorio"),
    ("Music is off", "La musique est coupée", "La música está desactivada"),
    ("Now playing: {name}", "En cours : {name}", "Sonando: {name}"),
    ("Nothing playing", "Aucune lecture", "No suena nada"),
    ("No music was found in your game files.", "Aucune musique trouvée dans vos fichiers de jeu.", "No se ha encontrado música en tus archivos del juego."),
    // Saves.
    ("1 star", "1 étoile", "1 estrella"),
    ("{n} stars", "{n} étoiles", "{n} estrellas"),
    ("The file is empty.", "Le fichier est vide.", "El archivo está vacío."),
    (
        "This is a save exported from a Wii (a data.bin file). It is locked with",
        "C'est une sauvegarde exportée d'une Wii (un fichier data.bin). Elle est verrouillée avec",
        "Es una partida exportada de una Wii (un archivo data.bin). Está bloqueada con",
    ),
    (
        "the console's own keys, which the launcher does not carry: it opens the file",
        "les clés de la console, que le lanceur n'a pas : il ouvre le fichier",
        "las claves de la consola, que el lanzador no tiene: abre el archivo",
    ),
    (
        "with a key file of yours (Save Options, Save Key File), then choose it again.",
        "avec un fichier de clé à vous (Options de sauvegarde, Fichier de clé), puis choisissez-la à nouveau.",
        "con un archivo de clave tuyo (Opciones de partida, Archivo de clave), y vuelve a elegirla.",
    ),
    (
        "Or import it into Dolphin first (Tools, Import Wii Save), then choose the",
        "Ou importez-la d'abord dans Dolphin (Outils, Importer une sauvegarde Wii), puis choisissez le",
        "O impórtala primero en Dolphin (Herramientas, Importar partida de Wii) y elige el",
    ),
    (
        "GameData.bin that Dolphin keeps, or Dolphin's save folder.",
        "GameData.bin que garde Dolphin, ou le dossier de sauvegarde de Dolphin.",
        "GameData.bin que guarda Dolphin, o la carpeta de partidas de Dolphin.",
    ),
    (
        "The save key file you chose does not open this save (a data.bin file).",
        "Le fichier de clé choisi n'ouvre pas cette sauvegarde (un fichier data.bin).",
        "El archivo de clave elegido no abre esta partida (un archivo data.bin).",
    ),
    (
        "Choose another one in Save Options, Save Key File.",
        "Choisissez-en un autre dans Options de sauvegarde, Fichier de clé.",
        "Elige otro en Opciones de partida, Archivo de clave.",
    ),
    ("Save Key File", "Fichier de clé", "Archivo de clave"),
    ("The save key file is chosen.", "Le fichier de clé est choisi.", "El archivo de clave está elegido."),
    ("The save key file does not open this data.bin", "Le fichier de clé n'ouvre pas ce data.bin", "El archivo de clave no abre este data.bin"),
    ("The save key file cannot be used", "Le fichier de clé est inutilisable", "El archivo de clave no se puede usar"),
    (
        "Choose the key file for a console's data.bin",
        "Choisissez le fichier de clé d'un data.bin de console",
        "Elige el archivo de clave de un data.bin de consola",
    ),
    ("This is the save's picture file (banner.bin), not the save.", "C'est le fichier d'image de la sauvegarde (banner.bin), pas la sauvegarde.", "Es el archivo de imagen de la partida (banner.bin), no la partida."),
    ("The save itself is called {SAVE_FILE}.", "La sauvegarde elle-même s'appelle {SAVE_FILE}.", "La partida en sí se llama {SAVE_FILE}."),
    (
        "This is a zip file, which the launcher does not open.",
        "C'est un fichier zip, que le lanceur n'ouvre pas.",
        "Es un archivo zip, que el lanzador no abre.",
    ),
    (
        "Take {SAVE_FILE} out of it first, then choose that file.",
        "Sortez-en d'abord {SAVE_FILE}, puis choisissez ce fichier.",
        "Saca primero {SAVE_FILE} de él y elige después ese archivo.",
    ),
    (
        "This is the console's settings file (SYSCONF), not the save.",
        "C'est le fichier de réglages de la console (SYSCONF), pas la sauvegarde.",
        "Es el archivo de ajustes de la consola (SYSCONF), no la partida.",
    ),
    ("This is a zip file", "C'est un fichier zip", "Es un archivo zip"),
    ("This is the console's settings file, not the save", "C'est le fichier de réglages de la console, pas la sauvegarde", "Es el archivo de ajustes de la consola, no la partida"),
    (
        "Another program has the file open (Dolphin does while it plays a game). Close it there, then try again.",
        "Un autre programme a ouvert le fichier (Dolphin le fait pendant une partie). Fermez-le là, puis réessayez.",
        "Otro programa tiene abierto el archivo (Dolphin lo hace mientras juega). Ciérralo allí e inténtalo de nuevo.",
    ),
    ("The file is only {n} bytes long; a save is {size} bytes.", "Le fichier ne fait que {n} octets ; une sauvegarde en fait {size}.", "El archivo solo tiene {n} bytes; una partida tiene {size}."),
    ("It was cut short or damaged.", "Il a été tronqué ou endommagé.", "Está incompleto o dañado."),
    ("The file is {n} bytes long; a save is {size} bytes.", "Le fichier fait {n} octets ; une sauvegarde en fait {size}.", "El archivo tiene {n} bytes; una partida tiene {size}."),
    ("It is not a save of this game.", "Ce n'est pas une sauvegarde de ce jeu.", "No es una partida de este juego."),
    ("This does not look like a save of this game.", "Ceci ne ressemble pas à une sauvegarde de ce jeu.", "No parece una partida de este juego."),
    (
        "The save is damaged: its check number does not match what is in it.",
        "La sauvegarde est endommagée : son nombre de contrôle ne correspond pas à son contenu.",
        "La partida está dañada: su número de control no coincide con su contenido.",
    ),
    ("The game would not accept it.", "Le jeu ne l'accepterait pas.", "El juego no la aceptaría."),
    ("The save is damaged: {what}.", "La sauvegarde est endommagée : {what}.", "La partida está dañada: {what}."),
    ("The save file is empty", "Le fichier de sauvegarde est vide", "El archivo de partida está vacío"),
    ("This is a console's locked data.bin", "C'est le data.bin verrouillé d'une console", "Es el data.bin bloqueado de una consola"),
    ("This is the picture file, not the save", "C'est le fichier d'image, pas la sauvegarde", "Es el archivo de imagen, no la partida"),
    ("The save file is cut short", "Le fichier de sauvegarde est tronqué", "El archivo de partida está incompleto"),
    ("The save file is the wrong size", "Le fichier de sauvegarde n'a pas la bonne taille", "El archivo de partida no tiene el tamaño correcto"),
    ("This is not a save of this game", "Ce n'est pas une sauvegarde de ce jeu", "No es una partida de este juego"),
    ("The save is damaged: its check number is wrong", "La sauvegarde est endommagée : son nombre de contrôle est faux", "La partida está dañada: su número de control es incorrecto"),
    ("The save is damaged: {what}", "La sauvegarde est endommagée : {what}", "La partida está dañada: {what}"),
    ("a file's settings block is broken", "le bloc de réglages d'un fichier est abîmé", "el bloque de ajustes de un archivo está roto"),
    ("a file's progress block is broken", "le bloc de progression d'un fichier est abîmé", "el bloque de progreso de un archivo está roto"),
    ("a file's settings block is missing a part", "il manque une partie au bloc de réglages d'un fichier", "al bloque de ajustes de un archivo le falta una parte"),
    ("by hand", "à la main", "a mano"),
    ("before playing", "avant de jouer", "antes de jugar"),
    (
        "The launcher and the game each keep their own last {AUTOMATIC_BACKUPS_KEPT}.",
        "Le lanceur et le jeu gardent chacun leurs {AUTOMATIC_BACKUPS_KEPT} dernières.",
        "El lanzador y el juego guardan cada uno sus últimas {AUTOMATIC_BACKUPS_KEPT}.",
    ),
    ("No backups yet.", "Aucune copie de sécurité pour l'instant.", "Aún no hay copias de seguridad."),
    ("1 backup, made by hand.", "1 copie de sécurité, faite à la main.", "1 copia de seguridad, hecha a mano."),
    ("1 backup. {kept}", "1 copie de sécurité. {kept}", "1 copia de seguridad. {kept}"),
    ("{n} backups. {kept}", "{n} copies de sécurité. {kept}", "{n} copias de seguridad. {kept}"),
    ("{n} backups, {by_hand} made by hand. {kept}", "{n} copies de sécurité, dont {by_hand} faites à la main. {kept}", "{n} copias de seguridad, {by_hand} hechas a mano. {kept}"),
    (
        "A backup of your save could not be made first ({e}). Your save was not changed.",
        "Une copie de sécurité de votre sauvegarde n'a pas pu être faite d'abord ({e}). Votre sauvegarde n'a pas changé.",
        "No se ha podido hacer antes una copia de seguridad de tu partida ({e}). Tu partida no ha cambiado.",
    ),
    ("{e}. Your save was not changed.", "{e}. Votre sauvegarde n'a pas changé.", "{e}. Tu partida no ha cambiado."),
    (
        "The picture file the game keeps beside its save could not be made. Your save was not changed.",
        "Le fichier d'image que le jeu garde à côté de sa sauvegarde n'a pas pu être créé. Votre sauvegarde n'a pas changé.",
        "No se ha podido crear el archivo de imagen que el juego guarda junto a su partida. Tu partida no ha cambiado.",
    ),
    ("The backup could not be read ({e}).", "La copie de sécurité n'a pas pu être lue ({e}).", "No se ha podido leer la copia de seguridad ({e})."),
    ("The backup could not be made ({e}).", "La copie de sécurité n'a pas pu être faite ({e}).", "No se ha podido hacer la copia de seguridad ({e})."),
    ("The save could not be written there ({e}).", "La sauvegarde n'a pas pu être écrite là ({e}).", "No se ha podido escribir la partida ahí ({e})."),
    ("No save was found there.", "Aucune sauvegarde trouvée là.", "No se ha encontrado ninguna partida ahí."),
    ("Choose the {SAVE_FILE} file itself, or a folder that holds it.", "Choisissez le fichier {SAVE_FILE} lui-même, ou un dossier qui le contient.", "Elige el archivo {SAVE_FILE} en sí, o una carpeta que lo contenga."),
    ("The file could not be read ({e}).", "Le fichier n'a pas pu être lu ({e}).", "No se ha podido leer el archivo ({e})."),
    ("just now", "à l'instant", "ahora mismo"),
    ("{} min ago", "il y a {} min", "hace {} min"),
    ("{} h ago", "il y a {} h", "hace {} h"),
    ("{} days ago", "il y a {} jours", "hace {} días"),
    // Updates.
    (
        "NVIDIA DLSS: the DLSS upscaler is NVIDIA's own, used through NVIDIA Streamline.",
        "NVIDIA DLSS : la mise à l'échelle DLSS appartient à NVIDIA et passe par NVIDIA Streamline.",
        "NVIDIA DLSS: el escalador DLSS es de NVIDIA y se usa a través de NVIDIA Streamline.",
    ),
    ("Check Now", "Vérifier", "Comprobar"),
    ("Restart the Launcher", "Redémarrer le lanceur", "Reiniciar el lanzador"),
    ("Continue Update", "Continuer la mise à jour", "Continuar la actualización"),
    ("Update Now", "Mettre à jour", "Actualizar ahora"),
    ("Go Back", "Revenir en arrière", "Volver atrás"),
    ("Check at Start", "Au démarrage", "Al iniciar"),
    ("Install by Itself", "Installer seul", "Instalar solo"),
    ("Follow", "Suivre", "Seguir"),
    ("Updates", "Mises à jour", "Actualizaciones"),
    ("Can't update this copy", "Cette copie ne peut pas être mise à jour", "Esta copia no se puede actualizar"),
    ("Not available", "Non disponible", "No disponible"),
    ("Not checked yet", "Pas encore vérifié", "Aún no se ha comprobado"),
    ("Checking...", "Vérification...", "Comprobando..."),
    ("Up to date", "À jour", "Actualizado"),
    ("No release yet", "Aucune version publiée", "Aún no hay versiones"),
    ("{} is available", "{} est disponible", "{} está disponible"),
    ("Could not check", "Vérification impossible", "No se ha podido comprobar"),
    ("Step {} of {}", "Étape {} sur {}", "Paso {} de {}"),
    ("{} installed", "{} installé", "{} instalado"),
    ("The update did not work", "La mise à jour a échoué", "La actualización ha fallado"),
    ("An update was broken off", "Une mise à jour a été interrompue", "Se ha interrumpido una actualización"),
    ("Going back...", "Retour en arrière...", "Volviendo atrás..."),
    ("Installed", "Installé", "Instalado"),
    ("{}, before the first release", "{}, avant la première version", "{}, antes de la primera versión"),
    ("{}, made {}", "{}, faite {}", "{}, creada {}"),
    ("Reading...", "Lecture...", "Leyendo..."),
    ("Not known", "Inconnu", "Desconocido"),
    ("Not known: not in a checkout", "Inconnu : pas dans une copie de travail", "Desconocido: no está en una copia de trabajo"),
    ("Version", "Version", "Versión"),
    ("Commit", "Commit", "Commit"),
    ("State", "État", "Estado"),
    (
        "Build the project from its checkout, or get a new copy of the launcher, to use updates.",
        "Construisez le projet depuis sa copie de travail, ou procurez-vous une nouvelle copie du lanceur, pour les mises à jour.",
        "Crea el proyecto desde su copia de trabajo, o consigue una copia nueva del lanzador, para usar las actualizaciones.",
    ),
    ("Check at start", "Vérifier au démarrage", "Comprobar al iniciar"),
    ("Install by itself", "Installer tout seul", "Instalar solo"),
    ("Only numbered releases are offered.", "Seules les versions numérotées sont proposées.", "Solo se ofrecen las versiones numeradas."),
    (
        "The newest work is offered as soon as it lands, before it is in a release.",
        "Le travail le plus récent est proposé dès qu'il arrive, avant d'être dans une version.",
        "Lo más reciente se ofrece en cuanto llega, antes de estar en una versión.",
    ),
    (
        "Nothing about you is sent: the launcher only asks GitHub, through git, which versions exist.",
        "Rien sur vous n'est envoyé : le lanceur demande seulement à GitHub, via git, quelles versions existent.",
        "No se envía nada sobre ti: el lanzador solo pregunta a GitHub, mediante git, qué versiones hay.",
    ),
    ("Credits", "Crédits", "Créditos"),
    ("Log: {}", "Journal : {}", "Registro: {}"),
    ("Not checked yet. Choose Check Now.", "Pas encore vérifié. Choisissez Vérifier.", "Aún no se ha comprobado. Elige Comprobar."),
    ("Putting the version from before back...", "Remise en place de la version précédente...", "Restaurando la versión anterior..."),
    ("Asking GitHub which versions there are...", "Demande à GitHub des versions disponibles...", "Preguntando a GitHub qué versiones hay..."),
    ("checked {}", "vérifié {}", "comprobado {}"),
    ("No release has been published yet.", "Aucune version n'a encore été publiée.", "Aún no se ha publicado ninguna versión."),
    (
        "Checked {}. Nothing to install: the launcher will offer the first one when it comes.",
        "Vérifié {}. Rien à installer : le lanceur proposera la première version dès sa sortie.",
        "Comprobado {}. Nada que instalar: el lanzador ofrecerá la primera versión cuando salga.",
    ),
    ("New release", "Nouvelle version", "Nueva versión"),
    ("Checked", "Vérifié", "Comprobado"),
    ("New", "Nouveau", "Nuevo"),
    ("and {more} more", "et {more} de plus", "y {more} más"),
    ("Nothing was changed.", "Rien n'a été modifié.", "No se ha cambiado nada."),
    ("Step", "Étape", "Paso"),
    ("{#} of {#}: {}", "{} sur {} : {}", "{} de {}: {}"),
    ("Time taken", "Durée", "Tiempo empleado"),
    (
        "You can keep playing meanwhile: Play uses the old game until the new one is ready. Closing the launcher stops the update, and the next start can go on or go back.",
        "Vous pouvez continuer à jouer : Jouer utilise l'ancien jeu jusqu'à ce que le nouveau soit prêt. Fermer le lanceur arrête la mise à jour, et le prochain démarrage pourra la continuer ou revenir en arrière.",
        "Puedes seguir jugando mientras tanto: Jugar usa el juego antiguo hasta que el nuevo esté listo. Cerrar el lanzador detiene la actualización, y el próximo inicio podrá continuarla o volver atrás.",
    ),
    ("Updated to", "Mis à jour vers", "Actualizado a"),
    ("Restarting in {left} s.", "Redémarrage dans {left} s.", "Reiniciando en {left} s."),
    ("Restart the launcher to use the new version.", "Redémarrez le lanceur pour utiliser la nouvelle version.", "Reinicia el lanzador para usar la versión nueva."),
    ("The old version is still here and works.", "L'ancienne version est toujours là et fonctionne.", "La versión antigua sigue aquí y funciona."),
    (
        "Going back to the old version did not work by itself: {why} The next start of the launcher offers to go on or go back.",
        "Le retour à l'ancienne version n'a pas fonctionné tout seul : {why} Le prochain démarrage du lanceur proposera de continuer ou de revenir en arrière.",
        "La vuelta a la versión antigua no ha funcionado sola: {why} El próximo inicio del lanzador ofrecerá continuar o volver atrás.",
    ),
    ("Broken off", "Interrompue", "Interrumpida"),
    ("an update to {}", "une mise à jour vers {}", "una actualización a {}"),
    (
        "The launcher was closed while it was being installed. Continue Update carries on from there; Go Back puts the version from before back.",
        "Le lanceur a été fermé pendant l'installation. Continuer la mise à jour reprend à cet endroit ; Revenir en arrière remet la version précédente.",
        "El lanzador se cerró durante la instalación. Continuar la actualización sigue desde ahí; Volver atrás restaura la versión anterior.",
    ),
    (
        "To install it, first choose your extracted game folder on the Game Files screen: the update is built from your own game files.",
        "Pour l'installer, choisissez d'abord votre dossier de jeu extrait dans l'écran Fichiers du jeu : la mise à jour est construite à partir de vos fichiers.",
        "Para instalarla, elige primero tu carpeta del juego extraída en la pantalla Archivos del juego: la actualización se crea con tus propios archivos.",
    ),
    (
        "It is installed by itself. It is built on this PC from your own game files, which takes a while, and you can keep playing meanwhile.",
        "Elle s'installe toute seule. Elle est construite sur ce PC à partir de vos fichiers de jeu, ce qui prend un moment, et vous pouvez continuer à jouer.",
        "Se instala sola. Se crea en este PC con tus propios archivos del juego, lo que tarda un rato, y puedes seguir jugando mientras tanto.",
    ),
    (
        "Choose Update Now to install it. It is built on this PC from your own game files, which takes a while, and you can keep playing meanwhile.",
        "Choisissez Mettre à jour pour l'installer. Elle est construite sur ce PC à partir de vos fichiers de jeu, ce qui prend un moment, et vous pouvez continuer à jouer.",
        "Elige Actualizar ahora para instalarla. Se crea en este PC con tus propios archivos del juego, lo que tarda un rato, y puedes seguir jugando mientras tanto.",
    ),
    ("Close during an update?", "Fermer pendant une mise à jour ?", "¿Cerrar durante una actualización?"),
    ("Keep Updating", "Continuer", "Seguir actualizando"),
    ("Close during an extraction?", "Fermer pendant une extraction ?", "¿Cerrar durante una extracción?"),
    ("Close during an import?", "Fermer pendant une importation ?", "¿Cerrar durante una importación?"),
    ("The game program is in place.", "Le programme du jeu est en place.", "El programa del juego ya está en su sitio."),
    ("Keep Importing", "Continuer d'importer", "Seguir importando"),
    ("If you close the app now it stops, and what it", "Si vous fermez l'application maintenant, elle s'arrête,", "Si cierras ahora la aplicación, se detiene, y lo que"),
    ("unpacked so far is cleared away.", "et ce qu'elle a décompressé est effacé.", "ha descomprimido hasta ahora se borra."),
    ("Keep Extracting", "Continuer", "Seguir extrayendo"),
    ("An update is being installed.", "Une mise à jour est en cours d'installation.", "Se está instalando una actualización."),
    ("If you close the launcher now it stops, and the next time", "Si vous fermez le lanceur maintenant, elle s'arrête, et la prochaine fois", "Si cierras ahora el lanzador, se detiene, y la próxima vez"),
    ("you open it you can go on with the update or go back.", "vous pourrez continuer la mise à jour ou revenir en arrière.", "que lo abras podrás continuarla o volver atrás."),
    ("The game is being extracted from your disc image.", "Le jeu est en cours d'extraction depuis votre image disque.", "Se está extrayendo el juego de tu imagen de disco."),
    ("If you close the launcher now it stops, and what it", "Si vous fermez le lanceur maintenant, elle s'arrête, et ce qui", "Si cierras ahora el lanzador, se detiene, y lo que"),
    ("extracted so far is cleared away.", "a déjà été extrait est effacé.", "ya se haya extraído se borra."),
    ("Close during an install?", "Fermer pendant une installation ?", "¿Cerrar durante una instalación?"),
    ("Keep Installing", "Continuer", "Seguir instalando"),
    ("A mod is being installed.", "Un mod est en cours d'installation.", "Se está instalando un mod."),
    ("If you close the launcher now it stops, and what was", "Si vous fermez le lanceur maintenant, elle s'arrête, et ce qui", "Si cierras ahora el lanzador, se detiene, y lo que"),
    ("downloaded so far is cleared away.", "a déjà été téléchargé est effacé.", "ya se haya descargado se borra."),
    ("A mod is being installed: restart the launcher when it is done.", "Un mod est en cours d'installation : redémarrez le lanceur une fois terminé.", "Se está instalando un mod: reinicia el lanzador cuando termine."),
    ("Close Anyway", "Fermer quand même", "Cerrar de todos modos"),
    ("{} is installed.", "{} est installé.", "{} está instalado."),
    ("Restarting in {left} s", "Redémarrage dans {left} s", "Reiniciando en {left} s"),
    ("Update installed", "Mise à jour installée", "Actualización instalada"),
    ("Stay Here", "Rester ici", "Quedarse aquí"),
    ("Releases", "Versions", "Versiones"),
    ("Nightly", "Quotidienne", "Diaria"),
    // Text speeds and what the game does in the background.
    ("Faster", "Plus rapide", "Más rápida"),
    ("Instant", "Instantanée", "Instantánea"),
    ("Keep running", "Continuer", "Seguir"),
    ("Mute", "Couper le son", "Silenciar"),
    ("Pause", "Pause", "Pausa"),
    // Actions.
    ("Move Up", "Avancer", "Avanzar"),
    ("Move Down", "Reculer", "Retroceder"),
    ("Move Left", "Aller à gauche", "Ir a la izquierda"),
    ("Move Right", "Aller à droite", "Ir a la derecha"),
    ("Jump", "Sauter", "Saltar"),
    ("Shoot, Tongue", "Tirer, langue", "Disparar, lengua"),
    ("Crouch", "S'accroupir", "Agacharse"),
    ("Center Camera", "Recentrer", "Centrar cámara"),
    ("1 Button", "Bouton 1", "Botón 1"),
    ("2 Button", "Bouton 2", "Botón 2"),
    ("Pause (Minus)", "Pause (Moins)", "Pausa (Menos)"),
    ("Look Around", "Regarder", "Mirar"),
    ("Camera Back", "Vue de dos", "Vista detrás"),
    ("Camera Left", "Caméra gauche", "Cámara izq."),
    ("Camera Right", "Caméra droite", "Cámara der."),
    ("Spin", "Tourbillonner", "Girar"),
    ("Stick Up", "Stick haut", "Stick arriba"),
    ("Stick Down", "Stick bas", "Stick abajo"),
    ("Stick Left", "Stick gauche", "Stick izquierda"),
    ("Stick Right", "Stick droite", "Stick derecha"),
    ("A Button", "Bouton A", "Botón A"),
    ("B Button", "Bouton B", "Botón B"),
    ("Z Button", "Bouton Z", "Botón Z"),
    ("C Button", "Bouton C", "Botón C"),
    ("+ Button", "Bouton +", "Botón +"),
    ("- Button", "Bouton -", "Botón -"),
    ("Shake", "Secouer", "Agitar"),
    ("Power-up Bar", "Barre de bonus", "Barra de poderes"),
    ("Player List", "Liste des joueurs", "Lista de jugadores"),
    ("Chat", "Discussion", "Chat"),
    // Keys, mouse buttons and pad inputs.
    ("Up", "Haut", "Arriba"),
    ("Down", "Bas", "Abajo"),
    ("Left", "Gauche", "Izquierda"),
    ("Right", "Droite", "Derecha"),
    ("Space", "Espace", "Espacio"),
    ("Enter", "Entrée", "Intro"),
    ("Backspace", "Retour arr.", "Retroceso"),
    ("Caps Lock", "Verr. Maj", "Bloq Mayús"),
    ("L Shift", "Maj G", "Mayús izq."),
    ("R Shift", "Maj D", "Mayús der."),
    ("L Ctrl", "Ctrl G", "Ctrl izq."),
    ("R Ctrl", "Ctrl D", "Ctrl der."),
    ("L Alt", "Alt G", "Alt izq."),
    ("R Alt", "Alt Gr", "Alt der."),
    ("Insert", "Inser", "Insert"),
    ("Delete", "Suppr", "Supr"),
    ("Home", "Origine", "Inicio"),
    ("End", "Fin", "Fin"),
    ("Page Up", "Page préc.", "Re Pág"),
    ("Page Down", "Page suiv.", "Av Pág"),
    ("Num Enter", "Entrée num.", "Intro num."),
    ("Left Click", "Clic gauche", "Clic izquierdo"),
    ("Right Click", "Clic droit", "Clic derecho"),
    ("Middle Click", "Clic du milieu", "Clic central"),
    ("Mouse 4", "Souris 4", "Ratón 4"),
    ("Mouse 5", "Souris 5", "Ratón 5"),
    ("A / Cross", "A / Croix", "A / Equis"),
    ("B / Circle", "B / Rond", "B / Círculo"),
    ("Y / Triangle", "Y / Triangle", "Y / Triángulo"),
    ("X / Square", "X / Carré", "X / Cuadrado"),
    ("Back / Share", "Retour / Share", "Atrás / Share"),
    ("Start / Options", "Start / Options", "Start / Opciones"),
    ("Guide", "Guide", "Guía"),
    ("L Pad Click", "Clic pavé G", "Clic panel I"),
    ("R Pad Click", "Clic pavé D", "Clic panel D"),
    ("Touchpad", "Pavé tactile", "Panel táctil"),
    ("L Stick Click", "Clic stick G", "Clic stick I"),
    ("R Stick Click", "Clic stick D", "Clic stick D"),
    ("D-Pad Up", "Croix ↑", "Cruceta ↑"),
    ("D-Pad Down", "Croix ↓", "Cruceta ↓"),
    ("D-Pad Left", "Croix ←", "Cruceta ←"),
    ("D-Pad Right", "Croix →", "Cruceta →"),
    ("L Stick X", "Stick G X", "Stick I X"),
    ("L Stick Y", "Stick G Y", "Stick I Y"),
    ("R Stick X", "Stick D X", "Stick D X"),
    ("R Stick Y", "Stick D Y", "Stick D Y"),
    ("L Stick", "Stick G", "Stick I"),
    ("R Stick", "Stick D", "Stick D"),
    ("L Stick Up", "Stick G ↑", "Stick I ↑"),
    ("L Stick Down", "Stick G ↓", "Stick I ↓"),
    ("L Stick Left", "Stick G ←", "Stick I ←"),
    ("L Stick Right", "Stick G →", "Stick I →"),
    ("R Stick Up", "Stick D ↑", "Stick D ↑"),
    ("R Stick Down", "Stick D ↓", "Stick D ↓"),
    ("R Stick Left", "Stick D ←", "Stick D ←"),
    ("R Stick Right", "Stick D →", "Stick D →"),
    ("View", "Affichage", "Vista"),
    ("Cross", "Croix", "Equis"),
    ("Circle", "Rond", "Círculo"),
    ("Triangle", "Triangle", "Triángulo"),
    ("Square", "Carré", "Cuadrado"),
    ("Create", "Créer", "Crear"),
    ("Options", "Options", "Opciones"),
    ("Minus", "Moins", "Menos"),
    ("Plus", "Plus", "Más"),
    ("Touch controllers", "Manettes Touch", "Mandos Touch"),
    ("Index controllers", "Manettes Index", "Mandos Index"),
    ("Vive wands", "Manettes Vive", "Mandos Vive"),
    ("Mixed Reality controllers", "Manettes Mixed Reality", "Mandos Mixed Reality"),
    // Screens, monitors and HDR.
    ("Primary monitor", "Moniteur principal", "Monitor principal"),
    ("{}, primary", "{}, principal", "{}, principal"),
    // The monitor list's names: as short as the English, to fit as it does.
    ("{} ({}, primary)", "{} ({}, princ.)", "{} ({}, ppal.)"),
    ("Windows does not say whether this screen can show HDR.", "Windows n'indique pas si cet écran peut afficher le HDR.", "Windows no indica si esta pantalla puede mostrar HDR."),
    (
        "Linux does not say whether this screen can show HDR: the picture is HDR where the desktop offers it (KDE Plasma 6 on Wayland, gamescope), else SDR.",
        "Linux n'indique pas si cet écran peut afficher le HDR : l'image est en HDR là où le bureau le permet (KDE Plasma 6 sous Wayland, gamescope), sinon en SDR.",
        "Linux no indica si esta pantalla puede mostrar HDR: la imagen es HDR donde el escritorio lo ofrece (KDE Plasma 6 en Wayland, gamescope) y SDR en los demás casos.",
    ),
    ("This screen cannot show HDR.", "Cet écran ne peut pas afficher le HDR.", "Esta pantalla no puede mostrar HDR."),
    ("macOS does not say whether this screen can show HDR.", "macOS n'indique pas si cet écran peut afficher le HDR.", "macOS no indica si esta pantalla puede mostrar HDR."),
    (
        "This screen cannot show HDR. If it is an external screen that can, turn on High Dynamic Range for it in System Settings, under Displays.",
        "Cet écran ne peut pas afficher le HDR. S'il s'agit d'un écran externe qui le peut, activez Haute plage dynamique pour lui dans Réglages Système, sous Moniteurs.",
        "Esta pantalla no puede mostrar HDR. Si es una pantalla externa que puede, activa Alto rango dinámico para ella en Ajustes del Sistema, en Pantallas.",
    ),
    (
        "On a Mac the picture goes to the screen as extended dynamic range (EDR). 203 nits stands for the white of the Mac's own windows, and max brightness for how far above it the screen reaches now, which follows the brightness setting.",
        "Sur un Mac, l'image est envoyée à l'écran en plage dynamique étendue (EDR). 203 nits correspondent au blanc des fenêtres du Mac, et la luminosité max. à la hauteur que l'écran atteint au-dessus, qui suit le réglage de luminosité.",
        "En un Mac, la imagen va a la pantalla con rango dinámico extendido (EDR). 203 nits equivalen al blanco de las ventanas del Mac, y el brillo máximo a lo que la pantalla alcanza por encima, que sigue el ajuste de brillo.",
    ),
    (
        "HDR is off for this screen: turn it on in System Settings, under Displays.",
        "Le HDR est désactivé pour cet écran : activez-le dans Réglages Système, sous Moniteurs.",
        "El HDR está desactivado en esta pantalla: actívalo en Ajustes del Sistema, en Pantallas.",
    ),
    ("VR is not available on macOS.", "La RV n'est pas disponible sur macOS.", "La RV no está disponible en macOS."),
    (
        "HDR is off for this screen: turn it on in Windows' display settings.",
        "Le HDR est désactivé pour cet écran : activez-le dans les paramètres d'affichage de Windows.",
        "El HDR está desactivado en esta pantalla: actívalo en la configuración de pantalla de Windows.",
    ),
    // The game's settings menu.
    ("Gamepad connected", "Manette connectée", "Mando conectado"),
    ("Couldn't save your settings. Trying again...", "Impossible d'enregistrer vos réglages. Nouvel essai...", "No se han podido guardar tus ajustes. Reintentando..."),
    ("VR mode comes on the next time the game starts.", "Le mode RV s'active au prochain démarrage du jeu.", "El modo RV se activa la próxima vez que se inicie el juego."),
    ("VR mode goes off the next time the game starts.", "Le mode RV se désactive au prochain démarrage du jeu.", "El modo RV se desactiva la próxima vez que se inicie el juego."),
    ("What you did since the game last saved is lost.", "Ce que vous avez fait depuis la dernière sauvegarde du jeu sera perdu.", "Se perderá lo que hayas hecho desde la última vez que el juego guardó."),
    ("Restart the game?", "Redémarrer le jeu ?", "¿Reiniciar el juego?"),
    ("Quit the game?", "Quitter le jeu ?", "¿Salir del juego?"),
    ("Keep Playing", "Continuer à jouer", "Seguir jugando"),
    // The launcher's messages.
    ("Settings file damaged", "Fichier des réglages endommagé", "Archivo de ajustes dañado"),
    (
        "Your settings file could not be read, so the launcher started with the standard settings.",
        "Votre fichier des réglages n'a pas pu être lu : le lanceur a démarré avec les réglages standard.",
        "No se ha podido leer tu archivo de ajustes, así que el lanzador se ha iniciado con los ajustes estándar.",
    ),
    ("The damaged file was kept: {}", "Le fichier endommagé a été conservé : {}", "Se ha conservado el archivo dañado: {}"),
    ("Couldn't save settings: {e}", "Impossible d'enregistrer les réglages : {e}", "No se han podido guardar los ajustes: {e}"),
    ("Choose them on the Game Files screen, then press Play again.", "Choisissez-les dans l'écran Fichiers du jeu, puis appuyez de nouveau sur Jouer.", "Elígelos en la pantalla Archivos del juego y vuelve a pulsar Jugar."),
    ("Couldn't save settings", "Impossible d'enregistrer les réglages", "No se han podido guardar los ajustes"),
    ("Game not built yet", "Jeu pas encore construit", "El juego aún no está creado"),
    ("The game program hasn't been built yet, so there is nothing to start.", "Le programme du jeu n'est pas encore construit : il n'y a rien à lancer.", "El programa del juego aún no está creado, así que no hay nada que iniciar."),
    ("Your settings are saved and will be used once it exists.", "Vos réglages sont enregistrés et serviront dès qu'il existera.", "Tus ajustes están guardados y se usarán cuando exista."),
    ("Expected: {}", "Attendu : {}", "Se espera: {}"),
    ("Couldn't extract the game", "Impossible d'extraire le jeu", "No se ha podido extraer el juego"),
    ("Extracting the game from your disc image", "Extraction du jeu depuis votre image disque", "Extrayendo el juego de tu imagen de disco"),
    ("Game extracted: {} files, in {}", "Jeu extrait : {} fichiers, dans {}", "Juego extraído: {} archivos, en {}"),
    (
        "Game extracted into {}; the folder you chose meanwhile stays the game folder",
        "Jeu extrait dans {} ; le dossier choisi entre-temps reste le dossier du jeu",
        "Juego extraído en {}; la carpeta que elegiste mientras tanto sigue siendo la del juego",
    ),
    ("Choose your extracted game folder", "Choisissez votre dossier de jeu extrait", "Elige tu carpeta del juego extraída"),
    ("Choose your disc image", "Choisissez votre image disque", "Elige tu imagen de disco"),
    ("Disc images", "Images disque", "Imágenes de disco"),
    ("All files", "Tous les fichiers", "Todos los archivos"),
    ("Choose your common key file", "Choisissez votre fichier de clé commune", "Elige tu archivo de clave común"),
    ("Choose the common key file for this disc image", "Choisissez le fichier de clé commune de cette image disque", "Elige el archivo de clave común de esta imagen de disco"),
    ("Key files", "Fichiers de clé", "Archivos de clave"),
    ("Choose the texture pack's folder", "Choisissez le dossier du pack de textures", "Elige la carpeta del paquete de texturas"),
    ("The launcher's own folder can't be told.", "Le dossier du lanceur est introuvable.", "No se puede saber la carpeta del lanzador."),
    (
        "The launcher will copy the game out of\n{}\ninto\n{}\n(about 1.3 GB).\n\nThis takes up to a minute, with nothing on screen; the launcher opens when it is done.",
        "Le lanceur va copier le jeu de\n{}\nvers\n{}\n(environ 1,3 Go).\n\nCela prend jusqu'à une minute, sans rien à l'écran ; le lanceur s'ouvre une fois terminé.",
        "El lanzador copiará el juego de\n{}\na\n{}\n(unos 1,3 GB).\n\nTarda hasta un minuto, sin nada en pantalla; el lanzador se abre al terminar.",
    ),
    (
        "{problem}\n\nYes: choose the extracted game folder.\nNo: choose your disc image (.wbfs, .iso, .rvz or .wia) for the launcher to extract.\nCancel: close.",
        "{problem}\n\nOui : choisir le dossier de jeu extrait.\nNon : choisir votre image disque (.wbfs, .iso, .rvz ou .wia) pour que le lanceur l'extraie.\nAnnuler : fermer.",
        "{problem}\n\nSí: elegir la carpeta del juego extraída.\nNo: elegir tu imagen de disco (.wbfs, .iso, .rvz o .wia) para que el lanzador la extraiga.\nCancelar: cerrar.",
    ),
    ("Couldn't extract the game.\n\n{why}", "Impossible d'extraire le jeu.\n\n{why}", "No se ha podido extraer el juego.\n\n{why}"),
    ("Folder not found", "Dossier introuvable", "No se encuentra la carpeta"),
    // Disc images.
    ("The disc image can't be read: {e}", "L'image disque est illisible : {e}", "No se puede leer la imagen de disco: {e}"),
    (
        "This disc image keeps the game encrypted: choose its common key file first.",
        "Cette image disque garde le jeu chiffré : choisissez d'abord son fichier de clé commune.",
        "Esta imagen de disco tiene el juego cifrado: elige primero su archivo de clave común.",
    ),
    ("The common key file can't be used: {e}", "Le fichier de clé commune est inutilisable : {e}", "No se puede usar el archivo de clave común: {e}"),
    ("The extraction was stopped.", "L'extraction a été arrêtée.", "Se ha detenido la extracción."),
    // Updates.
    (
        "Git is not installed on this PC, so the launcher cannot ask GitHub for updates. Install Git for Windows, then check again.",
        "Git n'est pas installé sur ce PC : le lanceur ne peut pas demander les mises à jour à GitHub. Installez Git for Windows, puis vérifiez de nouveau.",
        "Git no está instalado en este PC, así que el lanzador no puede pedir actualizaciones a GitHub. Instala Git for Windows y vuelve a comprobar.",
    ),
    (
        "Could not reach GitHub. Check the internet connection, then check again.",
        "GitHub est injoignable. Vérifiez la connexion Internet, puis vérifiez de nouveau.",
        "No se ha podido conectar con GitHub. Comprueba la conexión a Internet y vuelve a comprobar.",
    ),
    (
        "GitHub did not let git in. Sign in to GitHub in git, then check again.",
        "GitHub a refusé l'accès à git. Connectez-vous à GitHub dans git, puis vérifiez de nouveau.",
        "GitHub no ha dejado entrar a git. Inicia sesión en GitHub en git y vuelve a comprobar.",
    ),
    ("GitHub took too long to answer. Try again in a moment.", "GitHub a mis trop de temps à répondre. Réessayez dans un instant.", "GitHub ha tardado demasiado en responder. Inténtalo de nuevo en un momento."),
    (
        "This copy of the launcher is not inside a git checkout of the project, so it cannot update itself. To update it, run a newer Cosmic Co-op setup program.",
        "Cette copie du lanceur n'est pas dans une copie de travail git du projet : elle ne peut pas se mettre à jour. Pour la mettre à jour, lancez un programme d'installation de Cosmic Co-op plus récent.",
        "Esta copia del lanzador no está dentro de una copia de trabajo de git del proyecto, así que no puede actualizarse. Para actualizarla, ejecuta un programa de instalación de Cosmic Co-op más reciente.",
    ),
    (
        "This copy of the project has no GitHub address, so it cannot update itself.",
        "Cette copie du projet n'a pas d'adresse GitHub : elle ne peut pas se mettre à jour.",
        "Esta copia del proyecto no tiene dirección de GitHub, así que no puede actualizarse.",
    ),
    ("Git took too long on this PC. Try again in a moment.", "Git a mis trop de temps sur ce PC. Réessayez dans un instant.", "Git ha tardado demasiado en este PC. Inténtalo de nuevo en un momento."),
    ("Git said: {}", "Git a dit : {}", "Git ha dicho: {}"),
    ("Could not start git: {e}", "Impossible de lancer git : {e}", "No se ha podido iniciar git: {e}"),
    (
        "This copy is not on main or on a release, so the launcher leaves it alone. Nothing was changed.",
        "Cette copie n'est ni sur main ni sur une version publiée : le lanceur n'y touche pas. Rien n'a été modifié.",
        "Esta copia no está en main ni en una versión publicada, así que el lanzador no la toca. No se ha cambiado nada.",
    ),
    ("Installing an update: step {} of {}", "Installation d'une mise à jour : étape {} sur {}", "Instalando una actualización: paso {} de {}"),
    ("Update {} installed: restarting in {} s", "Mise à jour {} installée : redémarrage dans {} s", "Actualización {} instalada: reiniciando en {} s"),
    ("Update {} installed: restart the launcher", "Mise à jour {} installée : redémarrez le lanceur", "Actualización {} instalada: reinicia el lanzador"),
    ("Update {} is available", "La mise à jour {} est disponible", "La actualización {} está disponible"),
    ("The last update did not work", "La dernière mise à jour a échoué", "La última actualización ha fallado"),
    (
        "The update is built from your own game files, so choose your extracted game folder on the Game Files screen first.",
        "La mise à jour est construite à partir de vos fichiers de jeu : choisissez d'abord votre dossier de jeu extrait dans l'écran Fichiers du jeu.",
        "La actualización se crea con tus propios archivos del juego, así que elige primero tu carpeta del juego extraída en la pantalla Archivos del juego.",
    ),
    ("The update is built from your own game files. {why}", "La mise à jour est construite à partir de vos fichiers de jeu. {why}", "La actualización se crea con tus propios archivos del juego. {why}"),
    (
        "The update is built from your own game files, and the chosen folder has no 'sys' folder. Extract the game again.",
        "La mise à jour est construite à partir de vos fichiers de jeu, et le dossier choisi n'a pas de dossier 'sys'. Extrayez de nouveau le jeu.",
        "La actualización se crea con tus propios archivos del juego, y la carpeta elegida no tiene carpeta 'sys'. Vuelve a extraer el juego.",
    ),
    ("The update stopped unexpectedly. See the log.", "La mise à jour s'est arrêtée de façon inattendue. Voir le journal.", "La actualización se ha detenido de forma inesperada. Consulta el registro."),
    ("The check stopped unexpectedly.", "La vérification s'est arrêtée de façon inattendue.", "La comprobación se ha detenido de forma inesperada."),
    ("Going back stopped unexpectedly. See the log.", "Le retour en arrière s'est arrêté de façon inattendue. Voir le journal.", "La vuelta atrás se ha detenido de forma inesperada. Consulta el registro."),
    ("Making the HD texture pack", "Création du pack de textures HD", "Creando el paquete de texturas HD"),
    ("Building the game", "Construction du jeu", "Creando el juego"),
    ("Building the build tool", "Construction de l'outil de construction", "Creando la herramienta de creación"),
    ("Getting the new version", "Récupération de la nouvelle version", "Obteniendo la versión nueva"),
    ("Checking this copy", "Vérification de cette copie", "Comprobando esta copia"),
    ("The HD texture pack is not finished", "Le pack de textures HD n'est pas terminé", "El paquete de texturas HD no está terminado"),
    ("The program {} was not found.", "Le programme {} est introuvable.", "No se encuentra el programa {}."),
    ("Could not start {}: {e}", "Impossible de lancer {} : {e}", "No se ha podido iniciar {}: {e}"),
    ("Choose the save to import", "Choisissez la sauvegarde à importer", "Elige la partida que importar"),
    ("Save files", "Fichiers de sauvegarde", "Archivos de partida"),
    ("Choose the folder that holds the save", "Choisissez le dossier qui contient la sauvegarde", "Elige la carpeta que contiene la partida"),
    ("Export your save", "Exporter votre sauvegarde", "Exportar tu partida"),
    // The save page and its questions.
    ("Back Up Save", "Faire une copie", "Hacer una copia"),
    ("Restore a Backup", "Restaurer une copie", "Restaurar una copia"),
    ("Export Save", "Exporter la sauvegarde", "Exportar la partida"),
    ("Open Save Folder", "Ouvrir le dossier", "Abrir la carpeta"),
    ("Delete Save", "Supprimer la sauvegarde", "Borrar la partida"),
    ("The game is running", "Le jeu est lancé", "El juego está abierto"),
    (
        "The game writes the save while you play, so changing it now",
        "Le jeu écrit la sauvegarde pendant que vous jouez : la changer maintenant",
        "El juego escribe la partida mientras juegas, así que cambiarla ahora",
    ),
    (
        "could lose or damage it. Close the game first, then try again.",
        "pourrait la perdre ou l'abîmer. Fermez d'abord le jeu, puis réessayez.",
        "podría perderla o dañarla. Cierra antes el juego y vuelve a intentarlo.",
    ),
    ("From Dolphin: {}", "De Dolphin : {}", "De Dolphin: {}"),
    ("From Dolphin: not usable as it is", "De Dolphin : inutilisable telle quelle", "De Dolphin: no se puede usar tal cual"),
    ("Choose a save file...", "Choisir un fichier de sauvegarde...", "Elegir un archivo de partida..."),
    ("Choose a save folder...", "Choisir un dossier de sauvegarde...", "Elegir una carpeta de partida..."),
    ("There are no backups yet.", "Il n'y a encore aucune copie de sécurité.", "Aún no hay copias de seguridad."),
    ("Backed up your save: {name}", "Copie de votre sauvegarde faite : {name}", "Copia de tu partida hecha: {name}"),
    (
        "There is no save folder yet: the game makes it when you start a file.",
        "Il n'y a pas encore de dossier de sauvegarde : le jeu le crée quand vous commencez un fichier.",
        "Aún no hay carpeta de partidas: el juego la crea cuando empiezas un archivo.",
    ),
    ("The backup:", "La copie de sécurité :", "La copia de seguridad:"),
    ("Your save now:", "Votre sauvegarde actuelle :", "Tu partida actual:"),
    ("Your save:", "Votre sauvegarde :", "Tu partida:"),
    ("The save to import:", "La sauvegarde à importer :", "La partida que importar:"),
    ("1: {}   2: {}   3: {}", "1 : {}   2 : {}   3 : {}", "1: {}   2: {}   3: {}"),
    ("File {}: {}", "Fichier {} : {}", "Archivo {}: {}"),
    ("{} stars, {}", "{} étoiles, {}", "{} estrellas, {}"),
    ("1 star, {}", "1 étoile, {}", "1 estrella, {}"),
    ("empty", "vide", "vacío"),
    ("begun", "commencé", "empezado"),
    ("begun, {}", "commencé, {}", "empezado, {}"),
    ("{}, {} stars", "{}, {} étoiles", "{}, {} estrellas"),
    ("{}, 1 star", "{}, 1 étoile", "{}, 1 estrella"),
    ("Your present save is kept first as a backup of its own.", "Votre sauvegarde actuelle est d'abord gardée en copie de sécurité.", "Tu partida actual se guarda antes como copia de seguridad."),
    ("Restore this backup?", "Restaurer cette copie ?", "¿Restaurar esta copia?"),
    ("Restore", "Restaurer", "Restaurar"),
    ("Cancel", "Annuler", "Cancelar"),
    ("Exported your save to {name}", "Sauvegarde exportée vers {name}", "Partida exportada a {name}"),
    ("That is the same save as the one you have.", "C'est la même sauvegarde que la vôtre.", "Es la misma partida que ya tienes."),
    (
        "Where it comes from is not known. If it is from one of the game's versions, it works here.",
        "Son origine est inconnue. Si elle vient d'une des versions du jeu, elle marche ici.",
        "No se sabe de dónde viene. Si es de una de las versiones del juego, sirve aquí.",
    ),
    (
        "It comes from the {} game, and works in this version too.",
        "Elle vient du jeu {} et marche aussi dans cette version.",
        "Viene del juego {} y también sirve en esta versión.",
    ),
    (
        "It comes from the Korean game, which is not supported yet,",
        "Elle vient du jeu coréen, qui n'est pas encore pris en charge,",
        "Viene del juego coreano, que aún no es compatible,",
    ),
    ("so the game may not accept it.", "donc le jeu pourrait la refuser.", "así que puede que el juego no la acepte."),
    ("Your present save is kept first as a backup.", "Votre sauvegarde actuelle est d'abord gardée en copie.", "Tu partida actual se guarda antes como copia."),
    ("Replace your save?", "Remplacer votre sauvegarde ?", "¿Sustituir tu partida?"),
    ("Replace", "Remplacer", "Sustituir"),
    ("Keep mine", "Garder la mienne", "Quedarme la mía"),
    ("Nothing to delete", "Rien à supprimer", "Nada que borrar"),
    ("There is no save yet.", "Il n'y a pas encore de sauvegarde.", "Aún no hay partida."),
    ("This removes all three files from the game.", "Cela retire les trois fichiers du jeu.", "Esto quita los tres archivos del juego."),
    (
        "A backup is kept first, and Restore a Backup brings it back.",
        "Une copie de sécurité est d'abord gardée, et Restaurer une copie la ramène.",
        "Antes se guarda una copia de seguridad, y Restaurar una copia la recupera.",
    ),
    ("Delete your save?", "Supprimer votre sauvegarde ?", "¿Borrar tu partida?"),
    ("You have no save yet.", "Vous n'avez pas encore de sauvegarde.", "Aún no tienes partida."),
    ("Your save now can't be read.", "Votre sauvegarde actuelle est illisible.", "Tu partida actual no se puede leer."),
    ("Your save was replaced.", "Votre sauvegarde a été remplacée.", "Tu partida se ha sustituido."),
    ("The backup was restored.", "La copie de sécurité a été restaurée.", "La copia de seguridad se ha restaurado."),
    ("Your save was deleted.", "Votre sauvegarde a été supprimée.", "Tu partida se ha borrado."),
    ("{done} The old one is kept in the backups.", "{done} L'ancienne est gardée dans les copies de sécurité.", "{done} La anterior se guarda en las copias de seguridad."),
    ("Save data", "Données de sauvegarde", "Datos de guardado"),
    ("Looking for your save...", "Recherche de votre sauvegarde...", "Buscando tu partida..."),
    ("Kept in: {}", "Gardée dans : {}", "Guardada en: {}"),
    ("No save yet. The game makes one when you start a file.", "Pas encore de sauvegarde. Le jeu en crée une quand vous commencez un fichier.", "Aún no hay partida. El juego crea una cuando empiezas un archivo."),
    ("Found: {SAVE_FILE}", "Trouvée : {SAVE_FILE}", "Encontrada: {SAVE_FILE}"),
    ("The save could not be read: {why}", "La sauvegarde n'a pas pu être lue : {why}", "No se ha podido leer la partida: {why}"),
    ("Last written: {}", "Dernière écriture : {}", "Última escritura: {}"),
    ("File {}", "Fichier {}", "Archivo {}"),
    ("Backups are kept in: {}", "Copies de sécurité gardées dans : {}", "Copias de seguridad guardadas en: {}"),
    // The game files' checks.
    ("Not set", "Non choisi", "Sin elegir"),
    ("Can't open the file: {e}", "Impossible d'ouvrir le fichier : {e}", "No se puede abrir el archivo: {e}"),
    ("The file is too small to be a disc image", "Le fichier est trop petit pour être une image disque", "El archivo es demasiado pequeño para ser una imagen de disco"),
    ("File not found", "Fichier introuvable", "Archivo no encontrado"),
    (
        "Wrong game: this disc is {}, expected Super Mario Galaxy 2 ({})",
        "Mauvais jeu : ce disque est {}, Super Mario Galaxy 2 ({}) attendu",
        "Juego equivocado: este disco es {}, se esperaba Super Mario Galaxy 2 ({})",
    ),
    ("{}, {} found, but the disc header is unusual: {}", "{}, {} trouvé, mais l'en-tête du disque est inhabituel : {}", "{}, {} encontrado, pero la cabecera del disco es inusual: {}"),
    ("Game found: {}, {} ({} image)", "Jeu trouvé : {}, {} (image {})", "Juego encontrado: {}, {} (imagen {})"),
    ("The Korean version is not supported yet ({})", "La version coréenne n'est pas encore prise en charge ({})", "La versión coreana aún no es compatible ({})"),
    ("This version of the game is not supported yet ({})", "Cette version du jeu n'est pas encore prise en charge ({})", "Esta versión del juego aún no es compatible ({})"),
    ("That is a folder, not a key file", "C'est un dossier, pas un fichier de clé", "Es una carpeta, no un archivo de clave"),
    ("Key file found", "Fichier de clé trouvé", "Archivo de clave encontrado"),
    (
        "A key file is 16 bytes, or 32 hex digits; this one is {} bytes",
        "Un fichier de clé fait 16 octets, ou 32 chiffres hexadécimaux ; celui-ci fait {} octets",
        "Un archivo de clave tiene 16 bytes, o 32 cifras hexadecimales; este tiene {} bytes",
    ),
    (
        "A key file is 16 bytes, or 32 hex digits; this one is {} bytes, with {digits} hex digits",
        "Un fichier de clé fait 16 octets, ou 32 chiffres hexadécimaux ; celui-ci fait {} octets, avec {digits} chiffres hexadécimaux",
        "Un archivo de clave tiene 16 bytes, o 32 cifras hexadecimales; este tiene {} bytes, con {digits} cifras hexadecimales",
    ),
    (
        "No game files here: pick the folder that holds 'files' and 'sys'",
        "Pas de fichiers du jeu ici : choisissez le dossier qui contient « files » et « sys »",
        "No hay archivos del juego aquí: elige la carpeta que contiene «files» y «sys»",
    ),
    (
        "Wrong game: this folder is {}, expected Super Mario Galaxy 2 ({})",
        "Mauvais jeu : ce dossier est {}, Super Mario Galaxy 2 ({}) attendu",
        "Juego equivocado: esta carpeta es {}, se esperaba Super Mario Galaxy 2 ({})",
    ),
    ("Game data found, but sys/main.dol is missing", "Données du jeu trouvées, mais sys/main.dol manque", "Datos del juego encontrados, pero falta sys/main.dol"),
    (
        "Not a whole extraction: {} missing. Extract the game again.",
        "Extraction incomplète : {} manquant. Extrayez de nouveau le jeu.",
        "Extracción incompleta: falta {}. Vuelve a extraer el juego.",
    ),
    ("Extracted game found: {}, {}", "Jeu extrait trouvé : {}, {}", "Juego extraído encontrado: {}, {}"),
    ("Extracted game found", "Jeu extrait trouvé", "Juego extraído encontrado"),
    (
        "1 of the disc's {all} files is missing or cut short, such as {first}. Extract the game again.",
        "1 des {all} fichiers du disque manque ou est tronqué : {first}. Extrayez de nouveau le jeu.",
        "Falta 1 de los {all} archivos del disco o está incompleto: {first}. Vuelve a extraer el juego.",
    ),
    (
        "{n} of the disc's {all} files are missing or cut short, such as {first}. Extract the game again.",
        "{n} des {all} fichiers du disque manquent ou sont tronqués, dont {first}. Extrayez de nouveau le jeu.",
        "Faltan {n} de los {all} archivos del disco o están incompletos, como {first}. Vuelve a extraer el juego.",
    ),
    ("No key needed for a {} image", "Pas de clé pour une image {}", "Una imagen {} no necesita clave"),
    ("Game files ready", "Fichiers du jeu prêts", "Archivos del juego listos"),
    ("Extracted folder: {why}", "Dossier extrait : {why}", "Carpeta extraída: {why}"),
    ("Disc image: {why}", "Image disque : {why}", "Imagen de disco: {why}"),
    ("Disc image set: add its key file, or an extracted folder", "Image disque choisie : ajoutez son fichier de clé, ou un dossier extrait", "Imagen de disco elegida: añade su archivo de clave o una carpeta extraída"),
    (
        "Disc image set: choose Extract Disc on the Game Files screen",
        "Image disque choisie : choisissez Extraire le disque sur l'écran Fichiers du jeu",
        "Imagen de disco elegida: elige Extraer el disco en la pantalla Archivos del juego",
    ),
    ("Choose your game files to play", "Choisissez vos fichiers du jeu pour jouer", "Elige tus archivos del juego para jugar"),
    // Extracting.
    ("{} can't be cleared away: {e}", "{} ne peut pas être vidé : {e}", "{} no se puede vaciar: {e}"),
    ("The game couldn't be copied out of {} into {}: {e}", "Le jeu n'a pas pu être copié de {} vers {} : {e}", "No se ha podido copiar el juego de {} a {}: {e}"),
    ("The game couldn't be read from the image: {why}.", "Le jeu n'a pas pu être lu dans l'image : {why}.", "No se ha podido leer el juego de la imagen: {why}."),
    ("The disc image can't be read: {why}.", "L'image disque est illisible : {why}.", "No se puede leer la imagen de disco: {why}."),
    ("{e} (the folder of the saves, {})", "{e} (le dossier des sauvegardes, {})", "{e} (la carpeta de las partidas, {})"),
    // The launcher's sound.
    ("Audio is off", "Son coupé", "Sonido apagado"),
    ("The sound device was taken out", "Le périphérique audio a été retiré", "Se ha quitado el dispositivo de sonido"),
    ("Playing on {name}", "Lecture sur {name}", "Sonando en {name}"),
    ("No audio output device found", "Aucune sortie audio trouvée", "No se ha encontrado ninguna salida de audio"),
    ("\"{}\" does not work; playing on {name}", "« {} » ne marche pas ; lecture sur {name}", "«{}» no funciona; sonando en {name}"),
    ("\"{}\" not found; playing on {name}", "« {} » introuvable ; lecture sur {name}", "«{}» no encontrado; sonando en {name}"),
    ("Unknown device", "Périphérique inconnu", "Dispositivo desconocido"),
    // What the launcher found in the game files.
    ("  {}", "  {}", "  {}"),
    ("Text font: {}", "Police du texte : {}", "Fuente del texto: {}"),
    ("Title font: {}", "Police des titres : {}", "Fuente de los títulos: {}"),
    ("Button pictures: {}", "Images des boutons : {}", "Imágenes de los botones: {}"),
    (
        "No usable font found ({} font files seen), so there is nothing to draw text with",
        "Aucune police utilisable ({} fichiers de police vus) : rien pour écrire le texte",
        "No hay ninguna fuente utilizable ({} archivos de fuente vistos): nada con que escribir el texto",
    ),
    (
        "No interface sounds chosen ({} wave files listed; pick them in {THEME_FILE_NAME})",
        "Aucun son d'interface choisi ({} fichiers de son listés ; choisissez-les dans {THEME_FILE_NAME})",
        "No hay sonidos de interfaz elegidos ({} archivos de sonido listados; elígelos en {THEME_FILE_NAME})",
    ),
    ("Sound ({role}): {}", "Son ({role}) : {}", "Sonido ({role}): {}"),
    ("Logo: 1 piece: {names}", "Logo : 1 pièce : {names}", "Logo: 1 pieza: {names}"),
    ("Logo: {count} pieces: {names}", "Logo : {count} pièces : {names}", "Logo: {count} piezas: {names}"),
    ("No logo picture found", "Aucune image de logo trouvée", "No se ha encontrado ninguna imagen de logo"),
    ("No backdrop textures found", "Aucune texture de fond trouvée", "No se han encontrado texturas de fondo"),
    ("Tiled backdrop: {}, {}x{}", "Fond en mosaïque : {}, {}x{}", "Fondo en mosaico: {}, {}x{}"),
    ("Band backdrop: {}, {}x{}", "Fond en bande : {}, {}x{}", "Fondo en franja: {}, {}x{}"),
    ("No world map skies found", "Aucun ciel de carte du monde trouvé", "No se han encontrado cielos de mapa del mundo"),
    ("World skies: {n} from {WORLD_SKIES}", "Ciels des mondes : {n} de {WORLD_SKIES}", "Cielos de los mundos: {n} de {WORLD_SKIES}"),
    ("Interface pieces found: {} of {}", "Pièces d'interface trouvées : {} sur {}", "Piezas de interfaz encontradas: {} de {}"),
    ("Music tracks named: {}", "Morceaux nommés : {}", "Pistas con nombre: {}"),
    ("Music: {} ({:.0} s, loops from {:.1} s)", "Musique : {} ({:.0} s, boucle depuis {:.1} s)", "Música: {} ({:.0} s, bucle desde {:.1} s)"),
    ("No title music stream found", "Aucune musique de titre trouvée", "No se ha encontrado música de título"),
    // The update's steps, as the build names them.
    ("Recompiling the game's code", "Recompilation du code du jeu", "Recompilando el código del juego"),
    ("HD texture pack", "Pack de textures HD", "Paquete de texturas HD"),
    ("Upscaler kits", "Kits de mise à l'échelle", "Kits de escalado"),
    ("Building the launcher", "Construction du lanceur", "Creando el lanzador"),
    ("The programs' icons", "Les icônes des programmes", "Los iconos de los programas"),
    ("Gamepad motion, touchpad and vibration", "Mouvement, pavé tactile, vibration", "Movimiento, panel táctil, vibración"),
    ("{tag}, with 1 later change", "{tag}, avec 1 changement de plus", "{tag}, con 1 cambio más"),
    ("{tag}, with {n} later changes", "{tag}, avec {n} changements de plus", "{tag}, con {n} cambios más"),
    ("1 change on the main branch", "1 changement sur la branche principale", "1 cambio en la rama principal"),
    ("{count} changes on the main branch", "{count} changements sur la branche principale", "{count} cambios en la rama principal"),
    ("The update could not be built: {step} failed.", "La mise à jour n'a pas pu être construite : échec de « {step} ».", "No se ha podido construir la actualización: ha fallado «{step}»."),
    ("The update could not be built: {step} failed. {last}", "La mise à jour n'a pas pu être construite : échec de « {step} ». {last}", "No se ha podido construir la actualización: ha fallado «{step}». {last}"),
    ("Git said: {line}", "Git a dit : {line}", "Git ha dicho: {line}"),
    (
        "A running program could not be moved out of the way: {e}. Nothing was changed.",
        "Un programme lancé n'a pas pu être mis de côté : {e}. Rien n'a changé.",
        "No se ha podido apartar un programa abierto: {e}. No se ha cambiado nada.",
    ),
    (
        "Files of this copy were changed by hand ({shown}), and updating could lose those changes, so nothing was changed. Put the files back or save them elsewhere, then update again.",
        "Des fichiers de cette copie ont été changés à la main ({shown}) et la mise à jour pourrait perdre ces changements : rien n'a changé. Remettez les fichiers ou gardez-les ailleurs, puis mettez à jour de nouveau.",
        "Se han cambiado a mano archivos de esta copia ({shown}) y actualizar podría perder esos cambios, así que no se ha cambiado nada. Devuelve los archivos o guárdalos en otro sitio y vuelve a actualizar.",
    ),
    (
        "Files of this copy were changed by hand ({shown} and {more} more), and updating could lose those changes, so nothing was changed. Put the files back or save them elsewhere, then update again.",
        "Des fichiers de cette copie ont été changés à la main ({shown} et {more} de plus) et la mise à jour pourrait perdre ces changements : rien n'a changé. Remettez les fichiers ou gardez-les ailleurs, puis mettez à jour de nouveau.",
        "Se han cambiado a mano archivos de esta copia ({shown} y {more} más) y actualizar podría perder esos cambios, así que no se ha cambiado nada. Devuelve los archivos o guárdalos en otro sitio y vuelve a actualizar.",
    ),
    (
        "This copy is on the branch '{branch}', not on main, so the launcher leaves it alone. Nothing was changed.",
        "Cette copie est sur la branche « {branch} », pas sur main : le lanceur n'y touche pas. Rien n'a changé.",
        "Esta copia está en la rama «{branch}», no en main, así que el lanzador no la toca. No se ha cambiado nada.",
    ),
    (
        "This copy has 1 change of its own that GitHub does not have, and updating could lose it, so nothing was changed.",
        "Cette copie a 1 changement à elle que GitHub n'a pas et la mise à jour pourrait le perdre : rien n'a changé.",
        "Esta copia tiene 1 cambio propio que GitHub no tiene y actualizar podría perderlo, así que no se ha cambiado nada.",
    ),
    (
        "This copy has {n} changes of its own that GitHub does not have, and updating could lose them, so nothing was changed.",
        "Cette copie a {n} changements à elle que GitHub n'a pas et la mise à jour pourrait les perdre : rien n'a changé.",
        "Esta copia tiene {n} cambios propios que GitHub no tiene y actualizar podría perderlos, así que no se ha cambiado nada.",
    ),
    ("{}  ({} x {lines})", "{}  ({} x {lines})", "{}  ({} x {lines})"),
    // Versions of the game: a game's version is the region it was sold in.
    ("North American", "nord-américain", "norteamericano"),
    ("European", "européen", "europeo"),
    ("Japanese", "japonais", "japonés"),
    ("Asian", "asiatique", "asiático"),
    ("Traditional Chinese", "chinois traditionnel", "chino tradicional"),
    ("This version of the game has one language.", "Cette version du jeu n'a qu'une langue.", "Esta versión del juego tiene un solo idioma."),
    ("The save of the {} game", "La sauvegarde du jeu {}", "La partida del juego {}"),
    ("Bring my save from the {} game: {}", "Reprendre ma sauvegarde du jeu {} : {}", "Traer mi partida del juego {}: {}"),
    ("Game built for another version: Play changes it", "Jeu construit pour une autre version : Jouer le change", "Juego creado para otra versión: Jugar lo cambia"),
    ("Building the game for {}: step {} of {}", "Construction du jeu pour {} : étape {} sur {}", "Creando el juego para {}: paso {} de {}"),
    ("Building the game: step {} of {}", "Construction du jeu : étape {} sur {}", "Creando el juego: paso {} de {}"),
    ("Changing the game to {}", "Changement du jeu pour {}", "Cambiando el juego a {}"),
    ("Changing to {}", "Changement pour {}", "Cambiando a {}"),
    ("The change to {} did not work", "Le changement pour {} n'a pas marché", "El cambio a {} no ha funcionado"),
    ("Change Version", "Changer de version", "Cambiar de versión"),
    ("Game version", "Version du jeu", "Versión del juego"),
    ("Game files", "Fichiers du jeu", "Archivos del juego"),
    ("Built for", "Construit pour", "Creado para"),
    ("Not built", "Non construit", "Sin crear"),
    ("Changed to", "Changé pour", "Cambiado a"),
    ("Putting the game's program for {} in place...", "Mise en place du programme du jeu pour {}...", "Poniendo en su sitio el programa del juego para {}..."),
    (
        "The game cannot be played until this is done, which takes some minutes the first time for each version. Closing the launcher stops it; the game's program stays as it was.",
        "On ne peut pas jouer tant que ce n'est pas fini, ce qui prend quelques minutes la première fois pour chaque version. Fermer le lanceur l'arrête ; le programme du jeu reste comme il était.",
        "No se puede jugar hasta que termine, y tarda unos minutos la primera vez de cada versión. Cerrar el lanzador lo detiene; el programa del juego queda como estaba.",
    ),
    (
        "The game cannot be played until it is done. The Updates screen shows how far it is.",
        "On ne peut pas jouer tant que ce n'est pas fini. L'écran Mises à jour montre l'avancement.",
        "No se puede jugar hasta que termine. La pantalla Actualizaciones muestra cómo va.",
    ),
    ("Building the game for {}: step {} of {}: {}", "Construction du jeu pour {} : étape {} sur {} : {}", "Creando el juego para {}: paso {} de {}: {}"),
    ("The game's program is still there, and built for {}.", "Le programme du jeu est toujours là, construit pour {}.", "El programa del juego sigue ahí, creado para {}."),
    ("The game's program could not be read: build the game again.", "Le programme du jeu n'a pas pu être lu : construisez de nouveau le jeu.", "No se ha podido leer el programa del juego: vuelve a crearlo."),
    (
        "Your game files are of {}, and the game was built for {}. Play asks to change it, or choose Change Version.",
        "Vos fichiers du jeu sont de {}, et le jeu a été construit pour {}. Jouer propose de le changer, ou choisissez Changer de version.",
        "Tus archivos del juego son de {}, y el juego se creó para {}. Jugar propone cambiarlo, o elige Cambiar de versión.",
    ),
    (
        "It is built for {}, and your game files are of {}. Play changes it, or choose Change Version.",
        "Il est construit pour {}, et vos fichiers du jeu sont de {}. Jouer le change, ou choisissez Changer de version.",
        "Está creado para {}, y tus archivos del juego son de {}. Jugar lo cambia, o elige Cambiar de versión.",
    ),
    ("Close while the game is built?", "Fermer pendant la construction du jeu ?", "¿Cerrar mientras se crea el juego?"),
    ("Keep Building", "Continuer", "Seguir creando"),
    ("The game is being built for another version.", "Le jeu est en cours de construction pour une autre version.", "Se está creando el juego para otra versión."),
    (
        "If you close the launcher now it stops, and the game's program",
        "Si vous fermez le lanceur maintenant, la construction s'arrête, et le programme du jeu",
        "Si cierras el lanzador ahora se detiene, y el programa del juego",
    ),
    (
        "stays as it was. Changing again goes on from what was built.",
        "reste comme il était. Un nouveau changement reprend là où on en était.",
        "queda como estaba. Un nuevo cambio sigue desde lo ya creado.",
    ),
    ("the North American version", "la version nord-américaine", "la versión norteamericana"),
    ("the European version", "la version européenne", "la versión europea"),
    ("the Japanese version", "la version japonaise", "la versión japonesa"),
    ("the Asian version", "la version asiatique", "la versión asiática"),
    ("Build the game for {}?", "Construire le jeu pour {} ?", "¿Crear el juego para {}?"),
    ("Recompiling the game's code for {}", "Recompilation du code du jeu pour {}", "Recompilando el código del juego para {}"),
    ("Building the game for {}", "Construction du jeu pour {}", "Creando el juego para {}"),
    ("The game for {}, built before from the same sources", "Le jeu pour {}, déjà construit à partir des mêmes sources", "El juego para {}, creado antes con las mismas fuentes"),
    ("Putting the game's program for this version in place", "Mise en place du programme du jeu pour cette version", "Poniendo en su sitio el programa del juego para esta versión"),
    ("Your game files are of {},", "Vos fichiers du jeu sont de {},", "Tus archivos del juego son de {},"),
    ("and the game was built for {}.", "et le jeu a été construit pour {}.", "y el juego se creó para {}."),
    ("Your game files are of {}.", "Vos fichiers du jeu sont de {}.", "Tus archivos del juego son de {}."),
    (
        "The game has to be built once for each version, which takes some minutes.",
        "Le jeu doit être construit une fois pour chaque version, ce qui prend quelques minutes.",
        "El juego se crea una vez para cada versión, y tarda unos minutos.",
    ),
    (
        "You can use the launcher meanwhile, but not play. Changing back later takes a second.",
        "Vous pouvez utiliser le lanceur entre-temps, mais pas jouer. Revenir plus tard prend une seconde.",
        "Puedes usar el lanzador mientras tanto, pero no jugar. Volver después tarda un segundo.",
    ),
    ("Build", "Construire", "Crear"),
    ("Not Now", "Pas maintenant", "Ahora no"),
    ("The game is built for {} now, but your game files are of another version", "Le jeu est construit pour {}, mais vos fichiers du jeu sont d'une autre version", "El juego está creado para {}, pero tus archivos del juego son de otra versión"),
    ("The game is built for {} now: press Play", "Le jeu est construit pour {} : appuyez sur Jouer", "El juego está creado para {}: pulsa Jugar"),
    ("The game can't be changed", "Le jeu ne peut pas être changé", "No se puede cambiar el juego"),
    ("Not now", "Pas maintenant", "Ahora no"),
    (
        "The game's program cannot be changed while it runs: Windows does not allow",
        "Le programme du jeu ne peut pas être changé pendant qu'il tourne : Windows ne le",
        "El programa del juego no se puede cambiar mientras funciona: Windows no lo",
    ),
    (
        "it, and the launcher does not move a running game out of the way.",
        "permet pas, et le lanceur ne déplace pas un jeu en cours.",
        "permite, y el lanzador no aparta un juego en marcha.",
    ),
    ("Close the game first, then try again.", "Fermez d'abord le jeu, puis réessayez.", "Cierra primero el juego y vuelve a intentarlo."),
    (
        "Go on with the update or go back first, on the Updates screen: it builds the game as well.",
        "Terminez la mise à jour ou revenez en arrière d'abord, dans l'écran Mises à jour : elle construit aussi le jeu.",
        "Continúa la actualización o vuelve atrás primero, en la pantalla Actualizaciones: también crea el juego.",
    ),
    ("An update is installed", "Une mise à jour est installée", "Hay una actualización instalada"),
    (
        "Restart the launcher first, to use it: then change the game's version.",
        "Redémarrez d'abord le lanceur pour l'utiliser : changez ensuite la version du jeu.",
        "Reinicia primero el lanzador para usarla: después cambia la versión del juego.",
    ),
    ("Change the game's version when it is done.", "Changez la version du jeu quand c'est fini.", "Cambia la versión del juego cuando termine."),
    ("The HD texture pack is being made or removed.", "Le pack de textures HD est en cours de construction ou de suppression.", "Se está creando o quitando el paquete de texturas HD."),
    ("Change the game's version when it is done, or stop it first.", "Changez la version du jeu quand c'est fini, ou arrêtez-le d'abord.", "Cambia la versión del juego cuando termine, o detenlo primero."),
    (
        "The game is being built for another version: make the HD texture pack when that is done.",
        "Le jeu est en cours de construction pour une autre version : faites le pack de textures HD ensuite.",
        "Se está creando el juego para otra versión: crea el paquete de texturas HD cuando termine.",
    ),
    (
        "This copy of Cosmic Co-op was made without the project's files, so it can only",
        "Cette copie de Cosmic Co-op a été faite sans les fichiers du projet, elle ne peut donc",
        "Esta copia de Cosmic Co-op se hizo sin los archivos del proyecto, así que solo puede",
    ),
    ("play the version it was built for.", "jouer que la version pour laquelle elle a été construite.", "jugar la versión para la que se creó."),
    (
        "To play another, make a new copy with the Cosmic Co-op setup program.",
        "Pour en jouer une autre, faites une nouvelle copie avec le programme d'installation de Cosmic Co-op.",
        "Para jugar otra, haz una copia nueva con el programa de instalación de Cosmic Co-op.",
    ),
    (
        "The game's program is not where the build puts it, so changing it would",
        "Le programme du jeu n'est pas où la construction le met : le changer",
        "El programa del juego no está donde lo deja la compilación, así que cambiarlo",
    ),
    ("not change the one that starts: {}", "ne changerait pas celui qui démarre : {}", "no cambiaría el que arranca: {}"),
    (
        "The game is built from your own game files, so choose your extracted game folder on the Game Files screen first.",
        "Le jeu est construit à partir de vos propres fichiers du jeu : choisissez d'abord votre dossier de jeu extrait dans l'écran Fichiers du jeu.",
        "El juego se crea a partir de tus propios archivos del juego: elige primero tu carpeta del juego extraída en la pantalla Archivos del juego.",
    ),
    (
        "The game is built from your own game files, and the chosen folder has no 'sys' folder. Extract the game again.",
        "Le jeu est construit à partir de vos propres fichiers du jeu, et le dossier choisi n'a pas de dossier « sys ». Extrayez de nouveau le jeu.",
        "El juego se crea a partir de tus propios archivos del juego, y la carpeta elegida no tiene carpeta «sys». Vuelve a extraer el juego.",
    ),
    ("The game has to be built for the {} version, once, with Rust's tools,", "Le jeu doit être construit une fois pour la version {}, avec les outils de Rust,", "El juego se tiene que crear una vez para la versión {}, con las herramientas de Rust,"),
    ("and Rust was not found on this {}.", "et Rust est introuvable sur ce {}.", "y no se encuentra Rust en este {}."),
    ("Install it from rustup.rs, then try again.", "Installez-le depuis rustup.rs, puis réessayez.", "Instálalo desde rustup.rs y vuelve a intentarlo."),
    ("The game could not be built for {}: {} failed.", "Le jeu n'a pas pu être construit pour {} : {} a échoué.", "No se ha podido crear el juego para {}: {} ha fallado."),
    ("The game could not be built for {}: {} failed: {}", "Le jeu n'a pas pu être construit pour {} : {} a échoué : {}", "No se ha podido crear el juego para {}: {} ha fallado: {}"),
    ("The build ended, but the game's program is {}, not built for {}.", "La construction est finie, mais le programme du jeu est {}, pas construit pour {}.", "La compilación terminó, pero el programa del juego está {}, no creado para {}."),
    ("The change stopped unexpectedly. See the log.", "Le changement s'est arrêté de façon inattendue. Voir le journal.", "El cambio se detuvo inesperadamente. Mira el registro."),
    (
        "The game's program for this version could not be put in place ({}). The one that was there is still there.",
        "Le programme du jeu pour cette version n'a pas pu être mis en place ({}). Celui qui était là y est toujours.",
        "No se ha podido poner en su sitio el programa del juego para esta versión ({}). El que estaba sigue ahí.",
    ),
    ("Esc", "Échap", "Esc"),
    // The title's options and the saves' list.
    ("Title", "Titre", "Título"),
    ("Intro on startup", "Intro au démarrage", "Intro al iniciar"),
    (
        "Plays the game's opening logos and intro when Cosmic Co-op starts. Off goes straight to the title.",
        "Joue les logos d'ouverture et l'intro du jeu au démarrage de Cosmic Co-op. Sur Non, on arrive directement au titre.",
        "Reproduce los logotipos de apertura y la introducción del juego al iniciar Cosmic Co-op. En No, va directo al título.",
    ),
    ("Cosmic Co-op logo", "Logo de Cosmic Co-op", "Logotipo de Cosmic Co-op"),
    (
        "Shows the Cosmic Co-op logo over the title screen.",
        "Affiche le logo de Cosmic Co-op sur l'écran titre.",
        "Muestra el logotipo de Cosmic Co-op sobre la pantalla de título.",
    ),
    ("Remember last choice", "Retenir le dernier choix", "Recordar la última opción"),
    (
        "Opens this menu on the item you picked last time.",
        "Ouvre ce menu sur l'élément choisi la dernière fois.",
        "Abre este menú en el elemento que elegiste la última vez.",
    ),
    ("Classic file select", "Sélection de fichier classique", "Selección de archivo clásica"),
    (
        "Play Solo goes to the game's own file select, with its three files kept apart from your saves, in place of the list of saves.",
        "Jouer en solo mène à la sélection de fichier du jeu, avec ses trois fichiers à part de vos sauvegardes, au lieu de la liste des sauvegardes.",
        "Jugar solo lleva a la selección de archivo del propio juego, con sus tres archivos aparte de tus partidas, en lugar de la lista de partidas.",
    ),
    ("The logo changes the next time the game starts.", "Le logo change au prochain démarrage du jeu.", "El logotipo cambia la próxima vez que se inicie el juego."),
    (
        "The file select changes the next time the game starts.",
        "La sélection de fichier change au prochain démarrage du jeu.",
        "La selección de archivo cambia la próxima vez que se inicie el juego.",
    ),
    ("Start on Starship Mario (skip the prologue)", "Commencer sur le vaisseau de Mario (sans le prologue)", "Empezar en la nave de Mario (sin el prólogo)"),
    ("New game (starts on Starship Mario)", "Nouvelle partie (sur le vaisseau de Mario)", "Partida nueva (empieza en la nave de Mario)"),
    ("{} Green", "{} vertes", "{} verdes"),
    ("Import Dolphin's save", "Importer la sauvegarde de Dolphin", "Importar la partida de Dolphin"),
    (
        "To import a GameData.bin from a Wii or Dolphin, drop it on this window.",
        "Pour importer un GameData.bin d'une Wii ou de Dolphin, déposez-le sur cette fenêtre.",
        "Para importar un GameData.bin de una Wii o de Dolphin, suéltalo en esta ventana.",
    ),
    ("Imported 1 save.", "1 sauvegarde importée.", "1 partida importada."),
    ("Imported {} saves.", "{} sauvegardes importées.", "{} partidas importadas."),
    ("Not imported: {}", "Non importé : {}", "No importado: {}"),
    // The VR page's server, views and first person rows.
    ("VR server", "Serveur RV", "Servidor RV"),
    (
        "Auto: the system's active VR runtime, then Virtual Desktop, Meta Link and SteamVR, whichever runs. One chosen here goes first. From the next start.",
        "Auto : le moteur RV actif du système, puis Virtual Desktop, Meta Link et SteamVR, selon celui qui tourne. Celui choisi ici passe en premier. Au prochain démarrage.",
        "Auto: el entorno RV activo del sistema y luego Virtual Desktop, Meta Link y SteamVR, el que esté en marcha. El elegido aquí va primero. Desde el próximo inicio.",
    ),
    (
        "Auto: WiVRn, Monado and SteamVR (ALVR too), whichever runs, then the system's active VR runtime. One chosen here goes first. From the next start.",
        "Auto : WiVRn, Monado et SteamVR (ALVR aussi), selon celui qui tourne, puis le moteur RV actif du système. Celui choisi ici passe en premier. Au prochain démarrage.",
        "Auto: WiVRn, Monado y SteamVR (también ALVR), el que esté en marcha, y luego el entorno RV activo del sistema. El elegido aquí va primero. Desde el próximo inicio.",
    ),
    ("Theater", "Cinéma", "Cine"),
    ("Immersive", "Immersive", "Inmersiva"),
    ("First person", "Première personne", "Primera persona"),
    (
        "In the headset the game is drawn without path tracing and without an upscaler: those are for the window.",
        "Dans le casque, le jeu est affiché sans path tracing ni mise à l'échelle : ils sont pour la fenêtre.",
        "En el visor el juego se dibuja sin path tracing ni escalador: esos son para la ventana.",
    ),
    ("Immersive and First person", "Immersive et Première personne", "Inmersiva y Primera persona"),
    ("Turning", "Rotation", "Giro"),
    ("Snap", "Par paliers", "A saltos"),
    ("Smooth", "Fluide", "Suave"),
    ("Snap angle", "Angle du palier", "Ángulo del salto"),
    ("Turn speed", "Vitesse de rotation", "Velocidad de giro"),
    ("{v:.0}° a second", "{v:.0}° par seconde", "{v:.0}° por segundo"),
    (
        "First person: the right stick turns you, a step at a time or smoothly.",
        "Première personne : le stick droit vous fait tourner, par paliers ou en continu.",
        "Primera persona: el stick derecho te gira, a saltos o de forma continua.",
    ),
    ("World size", "Taille du monde", "Tamaño del mundo"),
    ("Life size", "Taille réelle", "Tamaño real"),
    ("{:.0}% of life size", "{:.0}% de la taille réelle", "{:.0}% del tamaño real"),
    (
        "First person: how big the world is around you. Smaller is easier to get around in; at life size Mario is as tall as you.",
        "Première personne : la taille du monde autour de vous. Plus petit, on s'y déplace plus facilement ; en taille réelle, Mario est aussi grand que vous.",
        "Primera persona: lo grande que es el mundo a tu alrededor. Más pequeño es más fácil moverse; a tamaño real Mario es tan alto como tú.",
    ),
    ("Comfort vignette", "Vignette de confort", "Viñeta de confort"),
    (
        "First person, in play: the edges of your view darken while you turn or move, which eases motion sickness.",
        "Première personne, en jeu : les bords de la vue s'assombrissent quand vous tournez ou avancez, ce qui réduit le mal des transports.",
        "Primera persona, al jugar: los bordes de la vista se oscurecen cuando giras o te mueves, lo que reduce el mareo.",
    ),
    ("Panel width", "Largeur du panneau", "Anchura del panel"),
    ("Panel distance", "Distance du panneau", "Distancia del panel"),
    ("The panel the game's HUD and menus are on, in front of you.", "Le panneau de l'interface et des menus du jeu, devant vous.", "El panel de la interfaz y los menús del juego, delante de ti."),
    ("Player Count", "Nombre de joueurs", "Número de jugadores"),
    ("1P", "1J", "1J"),
    ("2P", "2J", "2J"),
    (
        "First person: with 2P, the window shows the game in third person, for a second player to play on.",
        "Première personne : avec 2J, la fenêtre montre le jeu à la troisième personne, pour un second joueur.",
        "Primera persona: con 2J, la ventana muestra el juego en tercera persona, para un segundo jugador.",
    ),
    ("Curve (Presets)", "Courbure (préréglages)", "Curvatura (preajustes)"),
    ("{:.0}%  {}, {fills:.0}°", "{:.0}%  {}, {fills:.0}°", "{:.0}%  {}, {fills:.0}°"),
    // Path tracing, the glows and HDR's format.
    ("Path tracing", "Path tracing", "Path tracing"),
    (
        "Traces the light: shadows of the level's lights, light bouncing between surfaces, reflections. It asks a lot of the graphics card.",
        "Trace la lumière : ombres des lumières du niveau, lumière qui rebondit entre les surfaces, reflets. Très exigeant pour la carte graphique.",
        "Traza la luz: sombras de las luces del nivel, luz que rebota entre las superficies, reflejos. Exige mucho a la tarjeta gráfica.",
    ),
    ("Light bounces", "Rebonds de lumière", "Rebotes de luz"),
    (
        "With more, light reaches further into the shade; each one costs more time.",
        "Avec plus de rebonds, la lumière va plus loin dans l'ombre ; chacun coûte du temps.",
        "Con más, la luz llega más adentro de la sombra; cada uno cuesta más tiempo.",
    ),
    ("Drop shadow when jumping", "Ombre au sol en sautant", "Sombra en el suelo al saltar"),
    (
        "In the air, Mario's shadow falls straight under him, to show where he will land.",
        "En l'air, l'ombre de Mario tombe juste sous lui, pour montrer où il va atterrir.",
        "En el aire, la sombra de Mario cae justo debajo de él, para mostrar dónde va a caer.",
    ),
    ("Ray Reconstruction", "Ray Reconstruction", "Ray Reconstruction"),
    (
        "NVIDIA's denoiser for the traced light, with DLSS as the upscaler. Off, or with another upscaler, the game's own.",
        "Le débruiteur de NVIDIA pour la lumière tracée, avec la mise à l'échelle DLSS. Désactivé, ou avec une autre mise à l'échelle, celui du jeu.",
        "El reductor de ruido de NVIDIA para la luz trazada, con DLSS como escalador. Desactivado, o con otro escalador, el propio del juego.",
    ),
    (
        "The light glows, sparkles and flames add in the 3D scenes: 100% is as the game draws them.",
        "La lumière que les lueurs, étincelles et flammes ajoutent aux scènes 3D : 100% est comme le jeu les dessine.",
        "La luz que los brillos, destellos y llamas añaden a las escenas 3D: 100% es como las dibuja el juego.",
    ),
    (
        "The world's brightest light goes past white, up to the max brightness. The HUD and menus stay at paper white.",
        "Les lumières les plus vives du monde dépassent le blanc, jusqu'à la luminosité max. L'interface et les menus restent au blanc papier.",
        "Las luces más vivas del mundo pasan del blanco, hasta el brillo máximo. La interfaz y los menús se quedan en el blanco papel.",
    ),
    ("HDR format", "Format HDR", "Formato HDR"),
    ("HDR10: what HDR screens take.", "HDR10 : ce que prennent les écrans HDR.", "HDR10: lo que aceptan las pantallas HDR."),
    (
        "scRGB: the same picture in Windows' own format, for a screen or driver that shows HDR10 wrongly.",
        "scRGB : la même image dans le format de Windows, pour un écran ou un pilote qui affiche mal le HDR10.",
        "scRGB: la misma imagen en el formato de Windows, para una pantalla o un controlador que muestra mal el HDR10.",
    ),
    ("The HDR format changes the next time the game starts.", "Le format HDR change au prochain démarrage du jeu.", "El formato HDR cambia la próxima vez que se inicie el juego."),
    (
        "The game is not showing HDR now: the test pictures show their true brightness once it does.",
        "Le jeu n'affiche pas le HDR en ce moment : les images de test auront leur vraie luminosité quand il le fera.",
        "El juego no está mostrando HDR ahora: las imágenes de prueba tendrán su brillo real cuando lo haga.",
    ),
    (
        "Paper white is over the max brightness: the HUD and menus are shown at the max brightness.",
        "Le blanc papier dépasse la luminosité max : l'interface et les menus sont affichés à la luminosité max.",
        "El blanco papel supera el brillo máximo: la interfaz y los menús se muestran al brillo máximo.",
    ),
    // Mods.
    ("Mods", "Mods", "Mods"),
    ("Open Mods Folder", "Ouvrir le dossier des mods", "Abrir la carpeta de mods"),
    ("Turned on, a mod plays from the game's next start.", "Activé, un mod se joue dès le prochain démarrage du jeu.", "Activado, un mod se juega desde el próximo inicio del juego."),
    (
        "No mods yet. Install one from GameBanana, or unpack one into the mods folder: a mod is a folder with a riivolution folder in it.",
        "Pas encore de mods. Installez-en un depuis GameBanana, ou décompressez-en un dans le dossier des mods : un mod est un dossier qui contient un dossier riivolution.",
        "Aún no hay mods. Instala uno desde GameBanana o descomprime uno en la carpeta de mods: un mod es una carpeta que contiene una carpeta riivolution.",
    ),
    (
        "Where two mods replace the same file, the one turned on first wins.",
        "Quand deux mods remplacent le même fichier, celui activé en premier l'emporte.",
        "Si dos mods reemplazan el mismo archivo, gana el que se activó primero.",
    ),
    ("Recycle Bin", "corbeille", "papelera de reciclaje"),
    ("Trash", "corbeille", "papelera"),
    (
        "Uninstall moves a mod's folder to the {}, where it can be got back from.",
        "Désinstaller déplace le dossier du mod dans la {}, d'où on peut le récupérer.",
        "Desinstalar mueve la carpeta del mod a la {}, de donde se puede recuperar.",
    ),
    ("Uninstalling...", "Désinstallation...", "Desinstalando..."),
    ("Installing...", "Installation...", "Instalando..."),
    ("Cancelling...", "Annulation...", "Cancelando..."),
    ("Unpacking...", "Décompression...", "Descomprimiendo..."),
    ("Starting...", "Démarrage...", "Iniciando..."),
    ("Downloading: {#} of {}", "Téléchargement : {} sur {}", "Descargando: {} de {}"),
    ("Downloading: {}", "Téléchargement : {}", "Descargando: {}"),
    ("Install Again", "Réinstaller", "Reinstalar"),
    ("Install this one", "Installer celui-ci", "Instalar este"),
    ("Try Again", "Réessayer", "Reintentar"),
    ("More", "Plus", "Más"),
    ("Files", "Fichiers", "Archivos"),
    ("About", "À propos", "Acerca de"),
    ("Version {}", "Version {}", "Versión {}"),
    ("by {}", "par {}", "de {}"),
    ("{#} downloads", "{} téléchargements", "{} descargas"),
    ("{#} download", "{} téléchargement", "{} descarga"),
    ("{#} likes", "{} j'aime", "{} me gusta"),
    ("{#} like", "{} j'aime", "{} me gusta"),
    ("{#} views", "{} vues", "{} visitas"),
    ("{#} view", "{} vue", "{} visita"),
    ("Updated {#}", "Mis à jour le {}", "Actualizado el {}"),
    ("Added {#}", "Ajouté le {}", "Añadido el {}"),
    ("{#} Jan {#}", "{} janvier {}", "{} de enero de {}"),
    ("{#} Feb {#}", "{} février {}", "{} de febrero de {}"),
    ("{#} Mar {#}", "{} mars {}", "{} de marzo de {}"),
    ("{#} Apr {#}", "{} avril {}", "{} de abril de {}"),
    ("{#} May {#}", "{} mai {}", "{} de mayo de {}"),
    ("{#} Jun {#}", "{} juin {}", "{} de junio de {}"),
    ("{#} Jul {#}", "{} juillet {}", "{} de julio de {}"),
    ("{#} Aug {#}", "{} août {}", "{} de agosto de {}"),
    ("{#} Sep {#}", "{} septembre {}", "{} de septiembre de {}"),
    ("{#} Oct {#}", "{} octobre {}", "{} de octubre de {}"),
    ("{#} Nov {#}", "{} novembre {}", "{} de noviembre de {}"),
    ("{#} Dec {#}", "{} décembre {}", "{} de diciembre de {}"),
    ("Picture {} of {}", "Image {} sur {}", "Imagen {} de {}"),
    ("Picture {} of {}: {}", "Image {} sur {} : {}", "Imagen {} de {}: {}"),
    ("GameBanana Page", "Page GameBanana", "Página en GameBanana"),
    ("Opens in your browser", "S'ouvre dans votre navigateur", "Se abre en tu navegador"),
    ("Back to the List", "Retour à la liste", "Volver a la lista"),
    ("Search GameBanana", "Chercher sur GameBanana", "Buscar en GameBanana"),
    ("Asking GameBanana...", "Interrogation de GameBanana...", "Preguntando a GameBanana..."),
    ("Asking GameBanana for more...", "Demande de la suite à GameBanana...", "Pidiendo más a GameBanana..."),
    ("Searching GameBanana...", "Recherche sur GameBanana...", "Buscando en GameBanana..."),
    ("Searching GameBanana's mods", "Recherche parmi les mods de GameBanana", "Buscando entre los mods de GameBanana"),
    ("Reading its page on GameBanana...", "Lecture de sa page sur GameBanana...", "Leyendo su página en GameBanana..."),
    ("{} mods on GameBanana", "{} mods sur GameBanana", "{} mods en GameBanana"),
    ("{} mods found on GameBanana", "{} mods trouvés sur GameBanana", "{} mods encontrados en GameBanana"),
    ("{} mod found on GameBanana", "{} mod trouvé sur GameBanana", "{} mod encontrado en GameBanana"),
    ("Mods from GameBanana", "Mods de GameBanana", "Mods de GameBanana"),
    ("GameBanana could not be reached: {}", "GameBanana est injoignable : {}", "No se ha podido contactar con GameBanana: {}"),
    ("GameBanana could not search: {}", "GameBanana n'a pas pu chercher : {}", "GameBanana no ha podido buscar: {}"),
    ("GameBanana lists no mods for the game.", "GameBanana ne liste aucun mod pour le jeu.", "GameBanana no tiene mods para el juego."),
    ("The rest of the list could not be had: {}", "La suite de la liste n'a pas pu être obtenue : {}", "No se ha podido obtener el resto de la lista: {}"),
    ("GameBanana's page of it could not be read: {}", "Sa page sur GameBanana n'a pas pu être lue : {}", "No se ha podido leer su página en GameBanana: {}"),
    (
        "Type 3 letters or more to search GameBanana. Until then, the list's mods with these letters in their names are shown.",
        "Tapez au moins 3 lettres pour chercher sur GameBanana. D'ici là, les mods de la liste dont le nom contient ces lettres sont affichés.",
        "Escribe 3 letras o más para buscar en GameBanana. Hasta entonces se muestran los mods de la lista con esas letras en el nombre.",
    ),
    ("GameBanana has no mods for the game that match “{}”.", "GameBanana n'a aucun mod pour le jeu qui corresponde à « {} ».", "GameBanana no tiene mods para el juego que coincidan con «{}»."),
    ("No mod in the list has “{}” in its name.", "Aucun mod de la liste n'a « {} » dans son nom.", "Ningún mod de la lista tiene «{}» en el nombre."),
    (
        "Install downloads the mod from GameBanana, if GameBanana's own scan of it is clean, checks it, unpacks it into the mods folder and turns it on.",
        "Installer télécharge le mod depuis GameBanana si l'analyse de GameBanana n'y trouve rien, le vérifie, le décompresse dans le dossier des mods et l'active.",
        "Instalar descarga el mod de GameBanana si el análisis de GameBanana sale limpio, lo comprueba, lo descomprime en la carpeta de mods y lo activa.",
    ),
    ("Installed. Turn it on or off under Installed.", "Installé. Activez-le ou désactivez-le sous Installé.", "Instalado. Actívalo o desactívalo en Instalado."),
    ("Installed and turned on.", "Installé et activé.", "Instalado y activado."),
    ("Installed; the copy before it is turned off.", "Installé ; la copie d'avant est désactivée.", "Instalado; la copia anterior está desactivada."),
    (
        "Installed and turned on as {}: it plays from the game's next start.",
        "Installé et activé sous le nom {} : il se joue dès le prochain démarrage du jeu.",
        "Instalado y activado como {}: se juega desde el próximo inicio del juego.",
    ),
    (
        "Installed and turned on as {}: it plays from the game's next start. What was installed of it before ({}) is turned off and kept in the mods folder: it can be turned on again under Installed.",
        "Installé et activé sous le nom {} : il se joue dès le prochain démarrage du jeu. Ce qui en était installé avant ({}) est désactivé et gardé dans le dossier des mods : on peut le réactiver sous Installé.",
        "Instalado y activado como {}: se juega desde el próximo inicio del juego. Lo que había instalado antes ({}) está desactivado y se conserva en la carpeta de mods: se puede volver a activar en Instalado.",
    ),
    ("Not installed: its page says why.", "Pas installé : sa page dit pourquoi.", "No instalado: su página dice por qué."),
    ("Not installed from here: {}", "Ne s'installe pas d'ici : {}", "No se instala desde aquí: {}"),
    ("it holds nothing: the mod's page says where it is", "il est vide : la page du mod dit où le trouver", "está vacío: la página del mod dice dónde está"),
    ("GameBanana keeps it archived", "GameBanana le garde en archive", "GameBanana lo tiene archivado"),
    ("GameBanana gives no MD5 to check it by", "GameBanana ne donne pas de MD5 pour le vérifier", "GameBanana no da un MD5 para comprobarlo"),
    ("it is not a zip, 7z or rar archive", "ce n'est pas une archive zip, 7z ou rar", "no es un archivo zip, 7z ni rar"),
    (
        "It has no file on GameBanana: its page there says where to get it.",
        "Il n'a pas de fichier sur GameBanana : sa page dit où le trouver.",
        "No tiene archivo en GameBanana: su página dice dónde conseguirlo.",
    ),
    ("None of its files can be installed from here: {} ({}).", "Aucun de ses fichiers ne s'installe d'ici : {} ({}).", "Ninguno de sus archivos se puede instalar desde aquí: {} ({})."),
    ("{} cannot be installed from here: {}.", "{} ne s'installe pas d'ici : {}.", "{} no se puede instalar desde aquí: {}."),
    ("{} could not be installed: {}.", "{} n'a pas pu être installé : {}.", "{} no se ha podido instalar: {}."),
    ("Also on {}: its GameBanana page has the links.", "Aussi sur {} : sa page GameBanana a les liens.", "También en {}: su página de GameBanana tiene los enlaces."),
    ("Another mod is being installed.", "Un autre mod est en cours d'installation.", "Se está instalando otro mod."),
    ("The install of {} was cancelled.", "L'installation de {} a été annulée.", "Se ha cancelado la instalación de {}."),
    ("The browser could not be opened.", "Le navigateur n'a pas pu être ouvert.", "No se ha podido abrir el navegador."),
    ("The mods folder could not be opened.", "Le dossier des mods n'a pas pu être ouvert.", "No se ha podido abrir la carpeta de mods."),
    ("No picture", "Pas d'image", "Sin imagen"),
    ("Uninstall this mod?", "Désinstaller ce mod ?", "¿Desinstalar este mod?"),
    ("Its folder is moved to the {}, where it can be got back from.", "Son dossier est déplacé dans la {}, d'où on peut le récupérer.", "Su carpeta se mueve a la {}, de donde se puede recuperar."),
    (
        "Its folder, {}, is moved to the {}, where it can be got back from.",
        "Son dossier, {}, est déplacé dans la {}, d'où on peut le récupérer.",
        "Su carpeta, {}, se mueve a la {}, de donde se puede recuperar.",
    ),
    (
        "Its {} folders ({}) are moved to the {}, where they can be got back from.",
        "Ses {} dossiers ({}) sont déplacés dans la {}, d'où on peut les récupérer.",
        "Sus {} carpetas ({}) se mueven a la {}, de donde se pueden recuperar.",
    ),
    (
        "The save it keeps of its own, in its folder, goes with it. Your own save is not touched.",
        "La sauvegarde qu'il garde dans son dossier part avec lui. Votre propre sauvegarde n'est pas touchée.",
        "La partida que guarda en su carpeta se va con él. Tu propia partida no se toca.",
    ),
    (
        "Close the game to uninstall a mod: it reads the mods' files while it runs.",
        "Fermez le jeu pour désinstaller un mod : il lit les fichiers des mods pendant qu'il tourne.",
        "Cierra el juego para desinstalar un mod: lee los archivos de los mods mientras está en marcha.",
    ),
    ("{} is not in the mods folder any more.", "{} n'est plus dans le dossier des mods.", "{} ya no está en la carpeta de mods."),
    ("{} is uninstalled: {} in the {}.", "{} est désinstallé : {} dans la {}.", "{} está desinstalado: {} en la {}."),
    ("its folder is", "son dossier est", "su carpeta está"),
    ("its folders are", "ses dossiers sont", "sus carpetas están"),
    ("{} could not be uninstalled: {}.", "{} n'a pas pu être désinstallé : {}.", "{} no se ha podido desinstalar: {}."),
    // Loadouts.
    ("Loadouts", "Profils", "Perfiles"),
    ("Used, a loadout plays from the game's next start.", "Utilisé, un profil se joue dès le prochain démarrage du jeu.", "Usado, un perfil se juega desde el próximo inicio del juego."),
    ("Use", "Utiliser", "Usar"),
    ("Rename", "Renommer", "Renombrar"),
    ("Save", "Enregistrer", "Guardar"),
    ("Save as New", "Enregistrer comme nouveau", "Guardar como nuevo"),
    ("Save to {}", "Enregistrer dans {}", "Guardar en {}"),
    (
        "No loadouts yet. Save as New keeps the mods turned on, in their order, to turn on together again with Use.",
        "Pas encore de profils. Enregistrer comme nouveau garde les mods activés, dans leur ordre, pour les réactiver ensemble avec Utiliser.",
        "Aún no hay perfiles. Guardar como nuevo guarda los mods activados, en su orden, para volver a activarlos juntos con Usar.",
    ),
    ("Loadout name", "Nom du profil", "Nombre del perfil"),
    ("No mods", "Aucun mod", "Ningún mod"),
    ("1 mod", "1 mod", "1 mod"),
    ("{#} mods", "{} mods", "{} mods"),
    ("1 not installed", "1 non installé", "1 sin instalar"),
    ("{#} not installed", "{} non installés", "{} sin instalar"),
    ("Loadout: {}", "Profil : {}", "Perfil: {}"),
    ("Loadout: {} (changed)", "Profil : {} (modifié)", "Perfil: {} (cambiado)"),
    ("No saved loadout has these mods", "Aucun profil enregistré n'a ces mods", "Ningún perfil guardado tiene estos mods"),
    ("Saved as {}.", "Enregistré sous {}.", "Guardado como {}."),
    ("Saved to {}.", "Enregistré dans {}.", "Guardado en {}."),
    ("Renamed to {}.", "Renommé en {}.", "Renombrado como {}."),
    ("Another loadout has that name: choose another.", "Un autre profil a ce nom : choisissez-en un autre.", "Otro perfil tiene ese nombre: elige otro."),
    ("That loadout is not there any more.", "Ce profil n'existe plus.", "Ese perfil ya no existe."),
    ("{#} loadouts is the most there can be: remove one first.", "{} profils au maximum : retirez-en un d'abord.", "{} perfiles como máximo: quita uno primero."),
    ("{} is in use: it plays from the game's next start.", "{} est utilisé : il se joue dès le prochain démarrage du jeu.", "{} está en uso: se juega desde el próximo inicio del juego."),
    ("In use. Not installed, so left off: {}.", "Utilisé. Non installé, désactivé : {}.", "En uso. No instalado, desactivado: {}."),
    ("In use. {#} not installed, so left off: {}.", "Utilisé. {} non installés, désactivés : {}.", "En uso. {} sin instalar, desactivados: {}."),
    ("Remove this loadout?", "Retirer ce profil ?", "¿Quitar este perfil?"),
    ("Its mods stay installed: only the loadout goes.", "Ses mods restent installés : seul le profil part.", "Sus mods siguen instalados: solo se va el perfil."),
    ("{} is removed. Its mods stay installed.", "{} est retiré. Ses mods restent installés.", "{} se ha quitado. Sus mods siguen instalados."),
    // Updates of a copy the setup program made, and what an update builds.
    ("Updated by RecompLauncher", "Mis à jour par RecompLauncher", "Lo actualiza RecompLauncher"),
    (
        "RecompLauncher keeps FaceShip up to date: it installs each new release itself.",
        "RecompLauncher garde FaceShip à jour : il installe lui-même chaque nouvelle version.",
        "RecompLauncher mantiene FaceShip al día: instala él mismo cada versión nueva.",
    ),
    ("Installed by", "Installé par", "Instalado por"),
    ("FaceShip's setup program", "le programme d'installation de FaceShip", "el programa de instalación de FaceShip"),
    (
        "This copy was made by the setup program, which updates it: only numbered releases are offered here. The newest work before a release needs a git checkout.",
        "Cette copie a été faite par le programme d'installation, qui la met à jour : seules les versions numérotées sont proposées ici. Le travail le plus récent, avant une version, demande un dépôt git.",
        "Esta copia la hizo el programa de instalación, que la actualiza: aquí solo se ofrecen versiones numeradas. Lo más nuevo, antes de una versión, necesita un repositorio git.",
    ),
    (
        "Nothing about you is sent: the launcher only asks GitHub which release is the newest, and downloads that release's setup program from it.",
        "Rien sur vous n'est envoyé : le lanceur demande seulement à GitHub quelle est la dernière version, et y télécharge son programme d'installation.",
        "No se envía nada sobre ti: el lanzador solo pregunta a GitHub cuál es la versión más nueva y descarga de ahí su programa de instalación.",
    ),
    (
        "An update makes the HD texture pack too, or finishes it: {}.",
        "Une mise à jour fait aussi le pack de textures HD, ou le termine : {}.",
        "Una actualización crea también el paquete de texturas HD, o lo termina: {}.",
    ),
    (
        "An update leaves the HD texture pack alone: one already made stays in use. Turn it on to make it at the next update; a pack left half made is gone on with.",
        "Une mise à jour ne touche pas au pack de textures HD : celui déjà fait reste utilisé. Activez-le pour le faire à la prochaine mise à jour ; un pack à moitié fait est repris.",
        "Una actualización no toca el paquete de texturas HD: el que ya está hecho sigue en uso. Actívalo para crearlo en la próxima actualización; uno a medio hacer se continúa.",
    ),
    (
        "An update fetches NVIDIA's DLSS kit once ({}): {}, for GeForce RTX cards.",
        "Une mise à jour télécharge une fois le kit DLSS de NVIDIA ({}) : {}, pour les cartes GeForce RTX.",
        "Una actualización descarga una vez el kit DLSS de NVIDIA ({}): {}, para tarjetas GeForce RTX.",
    ),
    (
        "An update does not fetch NVIDIA's DLSS kit ({}: {}, for GeForce RTX cards). A kit already fetched stays in use.",
        "Une mise à jour ne télécharge pas le kit DLSS de NVIDIA ({} : {}, pour les cartes GeForce RTX). Un kit déjà téléchargé reste utilisé.",
        "Una actualización no descarga el kit DLSS de NVIDIA ({}: {}, para tarjetas GeForce RTX). Un kit ya descargado sigue en uso.",
    ),
    (
        "Go Back puts the programs from before back; the new source stays, and the next update builds it.",
        "Revenir en arrière remet les programmes d'avant ; le nouveau code reste, et la prochaine mise à jour le construit.",
        "Volver atrás pone de nuevo los programas de antes; el código nuevo se queda, y la próxima actualización lo compila.",
    ),
    ("Go Back puts the version from before back.", "Revenir en arrière remet la version d'avant.", "Volver atrás pone de nuevo la versión de antes."),
    (
        "The launcher was closed while it was being installed. Continue Update carries on from there; {}",
        "Le lanceur a été fermé pendant l'installation. Continuer la mise à jour reprend de là ; {}",
        "El lanzador se cerró mientras se instalaba. Continuar la actualización sigue desde ahí; {}",
    ),
    ("It is installed by itself. {}", "Elle s'installe toute seule. {}", "Se instala sola. {}"),
    ("Choose Update Now to install it. {}", "Choisissez Mettre à jour pour l'installer. {}", "Elige Actualizar ahora para instalarla. {}"),
    (
        "This launcher installed that release before and is still the version it was, so it is not installed by itself again. Choose Update Now to install it once more. {}",
        "Ce lanceur a déjà installé cette version et il est resté le même : elle ne s'installe plus toute seule. Choisissez Mettre à jour pour l'installer encore une fois. {}",
        "Este lanzador ya instaló esa versión y sigue siendo el mismo, así que no se instala sola otra vez. Elige Actualizar ahora para instalarla de nuevo. {}",
    ),
    (
        "The launcher downloads this release's setup program from GitHub, checks it against the release's checksums, and runs it on this folder: it is built on this {} from your own game files, which takes a while, and you can keep playing meanwhile.",
        "Le lanceur télécharge le programme d'installation de cette version sur GitHub, le vérifie avec les sommes de contrôle et le lance sur ce dossier : tout est construit sur ce {} à partir de vos propres fichiers du jeu, ce qui prend un moment ; vous pouvez jouer pendant ce temps.",
        "El lanzador descarga de GitHub el programa de instalación de esta versión, lo comprueba con las sumas de control y lo ejecuta en esta carpeta: se crea en este {} a partir de tus propios archivos del juego, lo que lleva un rato, y mientras puedes seguir jugando.",
    ),
    (
        "It is built on this {} from your own game files, which takes a while, and you can keep playing meanwhile.",
        "Elle est construite sur ce {} à partir de vos propres fichiers du jeu, ce qui prend un moment ; vous pouvez jouer pendant ce temps.",
        "Se crea en este {} a partir de tus propios archivos del juego, lo que lleva un rato, y mientras puedes seguir jugando.",
    ),
    ("Downloading FaceShip's setup program: {#} of {#} MB", "Téléchargement du programme d'installation de FaceShip : {} sur {} Mo", "Descargando el programa de instalación de FaceShip: {} de {} MB"),
    ("Running the setup program", "Exécution du programme d'installation", "Ejecutando el programa de instalación"),
    (
        "This copy of the launcher is in neither a folder the FaceShip setup program made nor a git checkout of the project, so it cannot update itself. To update it, run a newer FaceShip setup program.",
        "Cette copie du lanceur n'est ni dans un dossier fait par le programme d'installation de FaceShip ni dans un dépôt git du projet : elle ne peut pas se mettre à jour. Pour la mettre à jour, lancez un programme d'installation de FaceShip plus récent.",
        "Esta copia del lanzador no está ni en una carpeta hecha por el programa de instalación de FaceShip ni en un repositorio git del proyecto, así que no puede actualizarse. Para actualizarla, ejecuta un programa de instalación de FaceShip más nuevo.",
    ),
    (
        "The HD texture pack is being made or removed. Update when it is done, or stop it first.",
        "Le pack de textures HD est en cours de construction ou de suppression. Mettez à jour quand c'est fini, ou arrêtez-le d'abord.",
        "Se está creando o quitando el paquete de texturas HD. Actualiza cuando termine, o detenlo primero.",
    ),
    ("There is nothing new to install.", "Il n'y a rien de nouveau à installer.", "No hay nada nuevo que instalar."),
    (
        "This copy has moved on since the update was broken off, so it is left as it is.",
        "Cette copie a changé depuis l'interruption de la mise à jour : elle est laissée comme elle est.",
        "Esta copia ha cambiado desde que se interrumpió la actualización, así que se deja como está.",
    ),
    (
        "Another update is already running, in this launcher or another. Wait for it to finish.",
        "Une autre mise à jour est déjà en cours, dans ce lanceur ou un autre. Attendez qu'elle finisse.",
        "Ya hay otra actualización en marcha, en este lanzador o en otro. Espera a que termine.",
    ),
    (
        "GitHub is taking no more questions from this network for now: it answers only so many an hour. Try again later.",
        "GitHub ne répond plus à ce réseau pour l'instant : il limite le nombre de demandes par heure. Réessayez plus tard.",
        "GitHub no acepta más preguntas de esta red por ahora: solo responde a cierto número por hora. Vuelve a intentarlo más tarde.",
    ),
    ("GitHub answered with an error ({}). Try again later.", "GitHub a répondu par une erreur ({}). Réessayez plus tard.", "GitHub respondió con un error ({}). Vuelve a intentarlo más tarde."),
    ("GitHub could not be asked: {}", "GitHub n'a pas pu être interrogé : {}", "No se ha podido preguntar a GitHub: {}"),
    (
        "GitHub's answer about the newest release could not be read. Try again later.",
        "La réponse de GitHub sur la dernière version n'a pas pu être lue. Réessayez plus tard.",
        "No se ha podido leer la respuesta de GitHub sobre la versión más nueva. Vuelve a intentarlo más tarde.",
    ),
    ("GitHub had nothing to answer with. Try again later.", "GitHub n'avait rien à répondre. Réessayez plus tard.", "GitHub no tenía nada que responder. Vuelve a intentarlo más tarde."),
    (
        "FaceShip {} is out, but its setup program for this system is not on its page yet. Check again later, or see {}",
        "FaceShip {} est sorti, mais son programme d'installation pour ce système n'est pas encore sur sa page. Vérifiez plus tard, ou voyez {}",
        "FaceShip {} ya ha salido, pero su programa de instalación para este sistema aún no está en su página. Compruébalo más tarde, o mira {}",
    ),
    (
        "FaceShip {} is out, but its releases have no setup program for this kind of computer. See {}",
        "FaceShip {} est sorti, mais sans programme d'installation pour ce type d'ordinateur. Voir {}",
        "FaceShip {} ya ha salido, pero sin programa de instalación para este tipo de ordenador. Mira {}",
    ),
    (
        "The download stopped: {}. Check the internet connection, then try again.",
        "Le téléchargement s'est arrêté : {}. Vérifiez la connexion internet, puis réessayez.",
        "La descarga se detuvo: {}. Comprueba la conexión a internet y vuelve a intentarlo.",
    ),
    (
        "The setup program that came is not the one the release lists (its checksum is another), so it is not used. Try again.",
        "Le programme d'installation reçu n'est pas celui de la version (sa somme de contrôle est différente) : il n'est pas utilisé. Réessayez.",
        "El programa de instalación recibido no es el que indica la versión (su suma de control es otra), así que no se usa. Vuelve a intentarlo.",
    ),
    // The save, its backups and the pack.
    (
        "Your save could not be read to back it up ({}). It was not changed.",
        "Votre sauvegarde n'a pas pu être lue pour être copiée ({}). Elle n'a pas été modifiée.",
        "No se ha podido leer tu partida para copiarla ({}). No se ha cambiado.",
    ),
    ("Your save could not be read ({}).", "Votre sauvegarde n'a pas pu être lue ({}).", "No se ha podido leer tu partida ({})."),
    ("There is no save to delete.", "Il n'y a pas de sauvegarde à supprimer.", "No hay partida que borrar."),
    ("There is no save to back up yet.", "Il n'y a pas encore de sauvegarde à copier.", "Aún no hay partida que copiar."),
    ("There is no save to export yet.", "Il n'y a pas encore de sauvegarde à exporter.", "Aún no hay partida que exportar."),
    ("Play when it is done.", "Jouez quand c'est fini.", "Juega cuando termine."),
    ("Built-in display", "Écran intégré", "Pantalla integrada"),
    // Whole sentences that others have in them, or that a template would take for its own.
    (
        "The build that added to it did not finish. Continue goes on where it stopped.",
        "La construction qui le complétait n'est pas terminée. Continuer reprend où elle s'est arrêtée.",
        "La creación que lo completaba no terminó. Continuar sigue donde se detuvo.",
    ),
    (
        "The graphics driver reset while the textures were made, even with the smallest pieces of work. Update the graphics driver, then try again: what was made is kept.",
        "Le pilote graphique a redémarré pendant la construction des textures, même avec les plus petits morceaux de travail. Mettez le pilote graphique à jour, puis réessayez : ce qui a été fait est gardé.",
        "El controlador gráfico se reinició mientras se creaban las texturas, incluso con los trozos de trabajo más pequeños. Actualiza el controlador gráfico y vuelve a intentarlo: lo que ya está hecho se conserva.",
    ),
    (
        "The graphics card's memory ran out while the textures were made, even with the smallest pieces of work. Close other programs that use the graphics card, then try again: what was made is kept.",
        "La mémoire de la carte graphique a manqué pendant la construction des textures, même avec les plus petits morceaux de travail. Fermez les autres programmes qui utilisent la carte graphique, puis réessayez : ce qui a été fait est gardé.",
        "La memoria de la tarjeta gráfica se agotó mientras se creaban las texturas, incluso con los trozos de trabajo más pequeños. Cierra los demás programas que usan la tarjeta gráfica y vuelve a intentarlo: lo que ya está hecho se conserva.",
    ),
    (
        "it upscales every texture on the GPU. This takes about 50 minutes on a fast card and can take hours on Steam Deck. An interrupted build resumes where it stopped",
        "il agrandit chaque texture sur la carte graphique. Compte environ 50 minutes sur une carte rapide et parfois plusieurs heures sur Steam Deck. Si la création est interrompue, elle reprend là où elle s’est arrêtée",
        "amplía cada textura en la tarjeta gráfica. Tarda unos 50 minutos con una tarjeta rápida y puede tardar horas en Steam Deck. Si se interrumpe, continúa donde se detuvo",
    ),
    (
        "DLSS upscaling with Ray Reconstruction (the path tracer's denoiser), frame generation and Reflex",
        "la mise à l'échelle DLSS avec Ray Reconstruction (le débruiteur du path tracing), la génération d'images et Reflex",
        "el escalador DLSS con Ray Reconstruction (el reductor de ruido del path tracing), la generación de fotogramas y Reflex",
    ),
    (
        "DLSS upscaling with Ray Reconstruction (the path tracer's denoiser)",
        "la mise à l'échelle DLSS avec Ray Reconstruction (le débruiteur du path tracing)",
        "el escalador DLSS con Ray Reconstruction (el reductor de ruido del path tracing)",
    ),
    (
        "NVIDIA's programs come under NVIDIA's own licences, which come with them in hd/kits/dlss. While DLSS is on in the game, NVIDIA's driver updater runs at each start and contacts NVIDIA.",
        "Les programmes de NVIDIA sont sous les licences de NVIDIA, fournies avec eux dans hd/kits/dlss. Quand DLSS est activé dans le jeu, l'outil de mise à jour de NVIDIA s'exécute à chaque démarrage et contacte NVIDIA.",
        "Los programas de NVIDIA tienen las licencias de NVIDIA, que vienen con ellos en hd/kits/dlss. Con DLSS activado en el juego, el actualizador de NVIDIA se ejecuta en cada inicio y contacta con NVIDIA.",
    ),
    (
        "NVIDIA's programs come under NVIDIA's own licences, which come with them in hd/kits/dlss. While DLSS is on in the game, NVIDIA's driver updater runs at each start; NVIDIA's driver README says it contacts NVIDIA only where the system's NGX configuration allows it (allow_ngx_updater in nvidia-ngx-conf.json).",
        "Les programmes de NVIDIA sont sous les licences de NVIDIA, fournies avec eux dans hd/kits/dlss. Quand DLSS est activé dans le jeu, l'outil de mise à jour de NVIDIA s'exécute à chaque démarrage ; selon le README du pilote de NVIDIA, il ne contacte NVIDIA que là où la configuration NGX du système le permet (allow_ngx_updater dans nvidia-ngx-conf.json).",
        "Los programas de NVIDIA tienen las licencias de NVIDIA, que vienen con ellos en hd/kits/dlss. Con DLSS activado en el juego, el actualizador de NVIDIA se ejecuta en cada inicio; según el README del controlador de NVIDIA, solo contacta con NVIDIA donde la configuración NGX del sistema lo permite (allow_ngx_updater en nvidia-ngx-conf.json).",
    ),
    // Why a mod could not be installed.
    ("the install was cancelled", "l'installation a été annulée", "se canceló la instalación"),
    ("{} is not a zip, 7z or rar archive", "{} n'est pas une archive zip, 7z ou rar", "{} no es un archivo zip, 7z ni rar"),
    (
        "{} is a {} archive, and nothing on this computer unpacks one: install 7-Zip, or unpack it yourself into the mods folder",
        "{} est une archive {}, et rien sur cet ordinateur ne l'ouvre : installez 7-Zip, ou décompressez-la vous-même dans le dossier des mods",
        "{} es un archivo {}, y nada en este ordenador lo abre: instala 7-Zip, o descomprímelo en la carpeta de mods",
    ),
    (
        "it has no riivolution folder with an XML file in it, so it is not a Riivolution mod: see its page on GameBanana for how it is used",
        "il n'a pas de dossier riivolution avec un fichier XML, ce n'est donc pas un mod Riivolution : voyez sa page sur GameBanana pour savoir comment il s'utilise",
        "no tiene una carpeta riivolution con un archivo XML, así que no es un mod de Riivolution: mira en su página de GameBanana cómo se usa",
    ),
    ("{} is refused: {}", "{} est refusé : {}", "{} se rechaza: {}"),
    ("{} could not be unpacked ({})", "{} n'a pas pu être décompressé ({})", "{} no se ha podido descomprimir ({})"),
    ("{} could not be read as a zip archive: {}", "{} n'a pas pu être lu comme archive zip : {}", "{} no se ha podido leer como archivo zip: {}"),
    ("it holds a link: not a mod", "il contient un lien : ce n'est pas un mod", "contiene un enlace: no es un mod"),
    ("it unpacks to more than {} GiB: not a mod", "décompressé, il dépasse {} Gio : ce n'est pas un mod", "descomprimido ocupa más de {} GiB: no es un mod"),
    ("it holds more than {} files: not a mod", "il contient plus de {} fichiers : ce n'est pas un mod", "contiene más de {} archivos: no es un mod"),
    ("{} holds a link ({}): not a mod", "{} contient un lien ({}) : ce n'est pas un mod", "{} contiene un enlace ({}): no es un mod"),
    ("{} holds a name that leaves its folder ({})", "{} contient un nom qui sort de son dossier ({})", "{} contiene un nombre que sale de su carpeta ({})"),
    ("{} unpacks to more than {} GiB: not a mod", "{} dépasse {} Gio une fois décompressé : ce n'est pas un mod", "{} ocupa más de {} GiB descomprimido: no es un mod"),
    (
        "{} came in damaged (its MD5 is {}, GameBanana's {}): try again",
        "{} est arrivé endommagé (son MD5 est {}, celui de GameBanana {}) : réessayez",
        "{} ha llegado dañado (su MD5 es {}, el de GameBanana {}): vuelve a intentarlo",
    ),
    (
        "the download went on to {}, not GameBanana: it is not kept",
        "le téléchargement est passé par {}, et non GameBanana : il n'est pas gardé",
        "la descarga pasó a {}, no a GameBanana: no se guarda",
    ),
    ("GameBanana's scan of it says \"{}\", not clean", "l'analyse de GameBanana dit \"{}\", et non clean", "el análisis de GameBanana dice \"{}\", no clean"),
    ("The settings file can't be opened: {}", "Le fichier des réglages ne peut pas être ouvert : {}", "No se puede abrir el archivo de ajustes: {}"),
];

/// A table entry with values in it, split at them: the pieces around them, in order.
struct Template {
    pieces: Vec<&'static str>,
    said: Vec<&'static str>,
    /// Which values are numbers (`{#}` in the English): the template is only for a text that has
    /// one there, and the number is written the way the language does. For templates of few words
    /// of their own, which a sentence would fit by chance ("{#} May {#}").
    numbers: Vec<bool>,
}

/// `text` split at its `{...}` values: the pieces around them (one more than there are values).
fn pieces(text: &'static str) -> Vec<&'static str> {
    let mut pieces = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        let Some(close) = rest[open..].find('}') else { break };
        pieces.push(&rest[..open]);
        rest = &rest[open + close + 1..];
    }
    pieces.push(rest);
    pieces
}

/// Which of the `{...}` values of `text` are numbers: those written `{#}`.
fn numbers(text: &str) -> Vec<bool> {
    text.split('{').skip(1).map(|rest| rest.starts_with('#')).collect()
}

/// The table, by language (French, then Spanish).
struct Tables {
    /// Texts without values.
    whole: [HashMap<&'static str, &'static str>; 2],
    /// Texts with values in them, longest first (the most particular one wins).
    templates: [Vec<Template>; 2],
    /// What texts without values come out as: said already, they stay as they are.
    said: [HashSet<&'static str>; 2],
}

fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let mut t = Tables { whole: Default::default(), templates: Default::default(), said: Default::default() };
        for entry in WORDS {
            for (column, said) in [entry.1, entry.2].into_iter().enumerate() {
                if entry.0.contains('{') {
                    let english = pieces(entry.0);
                    // Values next to each other could not be told apart in what is drawn.
                    if english.len() > 2 && english[1..english.len() - 1].iter().any(|p| p.is_empty()) {
                        continue;
                    }
                    t.templates[column].push(Template { pieces: english, said: pieces(said), numbers: numbers(entry.0) });
                } else {
                    t.whole[column].insert(entry.0, said);
                    t.said[column].insert(said);
                }
            }
        }
        for templates in &mut t.templates {
            templates.sort_by_key(|t| std::cmp::Reverse(t.pieces.iter().map(|p| p.len()).sum::<usize>()));
        }
        t
    })
}

/// A size such as `3.9 GB` or `276 MB` (the launcher's `size_words`) said the way the language
/// writes it: French has Go, Mo and Ko, and both French and Spanish a decimal comma.
fn size_said(column: usize, value: &str) -> Option<String> {
    let (number, unit) = value.split_once(' ')?;
    if !matches!(unit, "GB" | "MB" | "KB") || number.is_empty() || !number.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return None;
    }
    let unit = match (column, unit) {
        (0, "GB") => "Go",
        (0, "MB") => "Mo",
        (0, _) => "Ko",
        _ => unit,
    };
    Some(format!("{} {unit}", number.replace('.', ",")))
}

/// A number such as `47,754`, `9.5` or `9.5k` said the way the language writes it: thousands apart
/// by a space in French and a point in Spanish, and a decimal comma in both. None for what is
/// more than a number (a date).
fn number_said(column: usize, value: &str) -> Option<String> {
    let digits = value.strip_suffix(['k', 'M']).unwrap_or(value);
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit() || matches!(c, ',' | '.')) {
        return None;
    }
    let apart = if column == 0 { ' ' } else { '.' };
    let said = value.chars().map(|c| match c {
        ',' => apart,
        '.' => ',',
        other => other,
    });
    Some(said.collect())
}

/// Whether a value that was left as it is reads as a sentence in English, or part of one: more
/// than one word of letters.
fn is_a_phrase(value: &str) -> bool {
    value.split_whitespace().filter(|word| word.starts_with(char::is_alphabetic)).count() > 1
}

/// The table's column for `language`; none for English, which the table is written in.
fn column(language: Language) -> Option<usize> {
    match language.resolved() {
        // (The game is in German and Italian on Europe's disc; the port's own words are not.)
        Language::English | Language::German | Language::Italian | Language::Automatic => None,
        Language::French => Some(0),
        Language::Spanish => Some(1),
    }
}

impl Tables {
    /// `text` said by the first template it fits, its values said too where they are words: a
    /// whole text of the table, or a text that fits a template itself (two deep: "... could not be
    /// installed: ... is refused: ..." is a template in a template). The values that are phrases
    /// the table has nothing for go into `left`.
    fn with_values(&self, column: usize, text: &str, left: &mut Vec<String>) -> Option<String> {
        size_said(column, text).or_else(|| self.with_values_at(column, text, 0, left))
    }

    fn with_values_at(&self, column: usize, text: &str, depth: u8, left: &mut Vec<String>) -> Option<String> {
        'templates: for t in &self.templates[column] {
            let (first, last) = (t.pieces[0], t.pieces[t.pieces.len() - 1]);
            if t.said.len() != t.pieces.len()
                || text.len() < first.len() + last.len()
                || !text.starts_with(first)
                || !text.ends_with(last)
            {
                continue;
            }
            let mut values = Vec::new();
            let mut rest = &text[first.len()..text.len() - last.len()];
            for piece in &t.pieces[1..t.pieces.len() - 1] {
                let Some(at) = rest.find(piece) else { continue 'templates };
                values.push(&rest[..at]);
                rest = &rest[at + piece.len()..];
            }
            values.push(rest);
            if values.iter().zip(&t.numbers).any(|(value, &number)| number && !value.starts_with(|c: char| c.is_ascii_digit())) {
                continue;
            }
            // A template that begins with a value would take the sentence before its own for it:
            // "Not installed from here: it" of "Not installed from here: it is not a zip ...".
            // (Not so the number before a monitor's name: "1: Generic PnP Monitor (..., primary)".)
            if first.is_empty() && values[0].split_once(": ").is_some_and(|(before, _)| is_a_phrase(before)) {
                continue;
            }
            let mut out = String::from(t.said[0]);
            for ((value, piece), &number) in values.iter().zip(&t.said[1..]).zip(&t.numbers) {
                let said = self.whole[column].get(value).map(|said| said.to_string());
                let said = said.or_else(|| size_said(column, value));
                let said = said.or_else(|| if number { number_said(column, value) } else { None });
                let deeper = depth < 2 && !value.is_empty();
                match said.or_else(|| if deeper { self.with_values_at(column, value, depth + 1, left) } else { None }) {
                    Some(said) => out += &said,
                    None => {
                        if is_a_phrase(value) && !self.said[column].contains(value) {
                            left.push(value.to_string());
                        }
                        out += value;
                    }
                }
                out += piece;
            }
            return Some(out);
        }
        None
    }

    fn say(&self, column: usize, text: &str) -> Option<Cow<'static, str>> {
        if let Some(said) = self.whole[column].get(text) {
            return Some(Cow::Borrowed(said));
        }
        if self.said[column].contains(text) {
            return None;
        }
        self.with_values(column, text, &mut Vec::new()).map(Cow::Owned)
    }
}

/// `text` in `language`, where nothing keeps what was said (the operating system's dialogs).
pub fn say_in(language: Language, text: &str) -> String {
    match column(language).and_then(|c| tables().say(c, text)) {
        Some(said) => said.into_owned(),
        None => text.to_string(),
    }
}

/// The look's words in one language: [`Words::say`] puts a text in it, and keeps what it said,
/// as most texts are drawn every frame.
#[derive(Default)]
pub struct Words {
    language: Cell<Language>,
    said: RefCell<HashMap<String, String>>,
    as_written: Cell<bool>,
    /// The texts, and the phrases in them, that the table had nothing for, while they are asked for
    /// ([`Words::watch`]).
    missed: RefCell<Option<HashSet<String>>>,
}

impl Words {
    /// The language texts are said in from now on.
    pub fn set(&self, language: Language) {
        if self.language.replace(language) != language {
            self.said.borrow_mut().clear();
        }
    }

    pub fn language(&self) -> Language {
        self.language.get()
    }

    /// Runs `draw` with every text left as it is: what a player wrote may be one of the look's own words.
    pub fn as_written<T>(&self, draw: impl FnOnce() -> T) -> T {
        let before = self.as_written.replace(true);
        let drawn = draw();
        self.as_written.set(before);
        drawn
    }

    /// For tests: keeps the texts that are drawn in English for want of a translation from now on.
    pub fn watch(&self) {
        self.said.borrow_mut().clear();
        *self.missed.borrow_mut() = Some(HashSet::new());
    }

    /// Those kept since [`Words::watch`], in order.
    pub fn missed(&self) -> Vec<String> {
        let mut missed: Vec<String> = self.missed.borrow().iter().flatten().cloned().collect();
        missed.sort();
        missed
    }

    /// `text` in the language: as it is in English, or where the table has nothing for it.
    pub fn say<'a>(&self, text: &'a str) -> Cow<'a, str> {
        let Some(column) = column(self.language.get()).filter(|_| !self.as_written.get()) else { return Cow::Borrowed(text) };
        let t = tables();
        if let Some(said) = t.whole[column].get(text) {
            return Cow::Borrowed(said);
        }
        if t.said[column].contains(text) {
            return Cow::Borrowed(text);
        }
        if let Some(said) = self.said.borrow().get(text) {
            return Cow::Owned(said.clone());
        }
        let mut left = Vec::new();
        let said = t.with_values(column, text, &mut left).unwrap_or_else(|| {
            left.push(text.to_string());
            text.to_string()
        });
        if let Some(missed) = self.missed.borrow_mut().as_mut() {
            missed.extend(left);
        }
        self.keep_as(text, &said);
        Cow::Owned(said)
    }

    /// Notes that `text` is in the language already (a line of a text broken onto lines, or a
    /// text cut to fit), so that saying it again leaves it as it is.
    pub fn keep(&self, text: &str) {
        if column(self.language.get()).is_some() && !self.as_written.get() && !self.said.borrow().contains_key(text) {
            self.keep_as(text, text);
        }
    }

    fn keep_as(&self, text: &str, said: &str) {
        let mut kept = self.said.borrow_mut();
        // Texts with changing numbers in them (a countdown) are not kept for ever.
        if kept.len() > 4096 {
            kept.clear();
        }
        kept.insert(text.to_string(), said.to_string());
        if said != text {
            kept.insert(said.to_string(), said.to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_player_wrote_is_left_as_it_is() {
        let words = words(Language::French);
        assert_ne!(words.say("Off"), "Off");
        assert_eq!(words.as_written(|| words.say("Off").into_owned()), "Off");
        assert_ne!(words.say("Off"), "Off");
    }

    fn words(language: Language) -> Words {
        let words = Words::default();
        words.set(language);
        words
    }

    #[test]
    fn a_size_in_a_sentence_is_written_the_way_the_language_does() {
        let text = "HD texture pack installed: 4380 textures, 3.9 GB.";
        assert_eq!(words(Language::French).say(text), "Pack de textures HD installé : 4380 textures, 3,9 Go.");
        assert_eq!(words(Language::Spanish).say(text).matches("3,9 GB").count(), 1);
        assert_eq!(words(Language::English).say(text), text);
    }

    #[test]
    fn english_is_as_it_is_and_the_others_are_looked_up() {
        assert_eq!(words(Language::English).say("Speakers"), "Speakers");
        assert_eq!(words(Language::French).say("Speakers"), "Haut-parleurs");
        assert_eq!(words(Language::Spanish).say("Speakers"), "Altavoces");
        assert_eq!(words(Language::Spanish).say("A name the table does not have"), "A name the table does not have");
        assert_eq!(say_in(Language::French, "Choose your disc image"), "Choisissez votre image disque");
    }

    #[test]
    fn values_in_a_text_are_kept_and_said_too() {
        let french = words(Language::French);
        assert_eq!(french.say("144 fps"), "144 ips");
        assert_eq!(french.say("Follows what you play on. Now: Keyboard."), "Suit ce sur quoi vous jouez. Actuellement : Clavier.");
        assert_eq!(french.say("Cancels by itself in 5 s, or click anywhere"), "Annulation automatique dans 5 s, ou cliquez n'importe où");
        assert_eq!(french.say("1920 x 1080  (desktop)"), "1920 x 1080  (bureau)");
        let spanish = words(Language::Spanish);
        assert_eq!(spanish.say("Step 2 of 5"), "Paso 2 de 5");
        assert_eq!(spanish.say("Gamepad (Xbox)"), "Mando (Xbox)");
        assert_eq!(spanish.say("3 h ago"), "hace 3 h");
        assert_eq!(spanish.say("Binding: Jump"), "Asignación: Saltar");
    }

    #[test]
    fn a_value_that_fits_a_template_is_said_by_it() {
        let french = words(Language::French);
        assert_eq!(
            french.say("1: 12 stars, 2026-12-01 10:00   2: empty   3: 1 star, 2026-11-30 09:15"),
            "1 : 12 étoiles, 2026-12-01 10:00   2 : vide   3 : 1 étoile, 2026-11-30 09:15"
        );
        assert_eq!(french.say("7 of 10: Building the launcher"), "7 sur 10 : Construction du lanceur");
        assert_eq!(french.say("  Interface pieces found: 25 of 25"), "  Pièces d'interface trouvées : 25 sur 25");
        // Names are left as they are.
        let spanish = words(Language::Spanish);
        assert_eq!(spanish.say("Playing on Speakers (Realtek(R) Audio)"), "Sonando en Speakers (Realtek(R) Audio)");
        // The longer of two texts that start and end alike is tried first.
        let hand = |more: &str| {
            format!("Files of this copy were changed by hand (PLAN.md, a.rs, b.rs{more}), and updating could lose those changes, so nothing was changed. Put the files back or save them elsewhere, then update again.")
        };
        assert!(spanish.say(&hand(" and 2 more")).contains("(PLAN.md, a.rs, b.rs y 2 más) y actualizar"));
        assert!(spanish.say(&hand("")).contains("(PLAN.md, a.rs, b.rs) y actualizar"));
    }

    #[test]
    fn a_number_is_written_the_way_the_language_does() {
        let (french, spanish) = (words(Language::French), words(Language::Spanish));
        assert_eq!(french.say("47,754 downloads"), "47 754 téléchargements");
        assert_eq!(spanish.say("47,754 downloads"), "47.754 descargas");
        assert_eq!(french.say("9.5k likes"), "9,5k j'aime");
        assert_eq!(french.say("Downloading: 1.2 of 3.3 MB"), "Téléchargement : 1,2 sur 3,3 Mo");
        assert_eq!(french.say("Downloading: 312 KB"), "Téléchargement : 312 Ko");
        assert_eq!(french.say("Added 19 May 2026"), "Ajouté le 19 mai 2026");
        // A version is not one.
        assert_eq!(french.say("Version 1.2"), "Version 1.2");
    }

    #[test]
    fn a_template_of_few_words_takes_no_sentence_for_its_own() {
        for language in [Language::French, Language::Spanish] {
            let words = words(language);
            for text in ["Added Luigi voice lines", "Updated the textures", "What Mario would look like", "A room of its own: the game's", "You May like it"] {
                assert_eq!(words.say(text), text);
            }
        }
        assert_eq!(words(Language::French).say("3 of 10: Building the launcher").split(" : ").next(), Some("3 sur 10"));
    }

    #[test]
    fn a_reason_is_said_inside_the_sentence_that_gives_it() {
        let french = words(Language::French);
        for (text, said) in [
            ("Not installed from here: it is not a zip, 7z or rar archive", "Ne s'installe pas d'ici : ce n'est pas une archive zip, 7z ou rar"),
            ("A.zip could not be installed: A.zip could not be read as a zip archive: x.", "A.zip n'a pas pu être installé : A.zip n'a pas pu être lu comme archive zip : x."),
            (
                "A.7z could not be installed: A.7z is refused: it unpacks to more than 4 GiB: not a mod.",
                "A.7z n'a pas pu être installé : A.7z est refusé : décompressé, il dépasse 4 Gio : ce n'est pas un mod.",
            ),
        ] {
            assert_eq!(french.say(text), said);
        }
        assert_eq!(french.say("1: Generic PnP Monitor (2560x1440, primary)"), "1: Generic PnP Monitor (2560x1440, princ.)");
        assert_eq!(french.say("3.2 MB"), "3,2 Mo");
        assert_eq!(words(Language::Spanish).say("3.2 MB"), "3,2 MB");
    }

    #[test]
    fn a_phrase_left_in_english_inside_a_text_is_noted() {
        let french = words(Language::French);
        french.watch();
        french.say("Mod.7z could not be installed: a reason nobody translated.");
        french.say("Mod.7z could not be installed: Mod.7z is refused: it holds a link: not a mod.");
        assert_eq!(french.missed(), ["a reason nobody translated"]);
        assert_eq!(
            french.say("Mod.7z could not be installed: Mod.7z is refused: it holds a link: not a mod."),
            "Mod.7z n'a pas pu être installé : Mod.7z est refusé : il contient un lien : ce n'est pas un mod."
        );
    }

    #[test]
    fn what_was_said_is_not_said_again() {
        let french = words(Language::French);
        let once = french.say("144 fps").into_owned();
        assert_eq!(french.say(&once), once);
        french.keep("Une ligne d'un texte coupé");
        assert_eq!(french.say("Une ligne d'un texte coupé"), "Une ligne d'un texte coupé");
    }

    #[test]
    fn every_translation_has_the_values_of_its_english() {
        for (english, french, spanish) in WORDS {
            let count = |t: &str| t.matches('{').count();
            assert_eq!(count(english), count(french), "{english} / {french}");
            assert_eq!(count(english), count(spanish), "{english} / {spanish}");
            assert!(!french.is_empty() && !spanish.is_empty(), "{english}");
        }
    }

    /// The notes under the Upscaler row are plain constants of the settings page: one changed there
    /// without its line here would be English for a French or Spanish player.
    #[test]
    fn the_notes_under_the_upscaler_row_are_translated() {
        use crate::settings::{DLSS_UPDATER_NOTE, FSR4_CARD_NOTE, FSR4_NOTE, FSR_CARD_NOTE, FSR_OWN_NOTE, FSR_OWN_NOTE_HERE, FSR_OWN_NOTE_MAC, upscaler_missing_note};
        use sb4_settings::Upscaler;
        let notes = [
            FSR_OWN_NOTE,
            FSR_OWN_NOTE_HERE,
            FSR_OWN_NOTE_MAC,
            FSR_CARD_NOTE,
            DLSS_UPDATER_NOTE,
            FSR4_NOTE,
            FSR4_CARD_NOTE,
            upscaler_missing_note(Upscaler::Fsr),
            upscaler_missing_note(Upscaler::Fsr4),
            upscaler_missing_note(Upscaler::Xess),
            upscaler_missing_note(Upscaler::Dlss),
            upscaler_missing_note(Upscaler::MetalFx),
        ];
        for note in notes {
            for language in [Language::French, Language::Spanish] {
                assert_ne!(say_in(language, note), note, "{note:?} is English in {language:?}");
            }
        }
    }

    #[test]
    fn each_english_text_is_in_the_table_once() {
        let mut seen = HashSet::new();
        for (english, ..) in WORDS {
            assert!(seen.insert(*english), "{english} twice");
        }
    }

    /// A translation that is another English text would be said a second time as that one.
    #[test]
    fn no_translation_is_another_english_text_said_otherwise() {
        let t = tables();
        for column in 0..2 {
            for said in &t.said[column] {
                if let Some(again) = t.whole[column].get(said) {
                    assert_eq!(again, said, "{said:?} is said, and is also English for {again:?}");
                }
            }
        }
    }

    /// The game's message font, which the look draws its words in, has these letters in each
    /// language's copy; the table uses no others.
    #[test]
    fn the_table_uses_letters_the_message_font_has() {
        let font_has = |c: char| c.is_ascii() || "éèêëàâçîïôûùüœÉÈÀÇÔñáíóúÁÍÓÚÑ¿¡«»°’←→↑↓".contains(c);
        for (english, french, spanish) in WORDS {
            // (The English is what the pages draw, whose curly quotes the font has too.)
            assert!(english.chars().all(|c| font_has(c) || "“”".contains(c)), "{english:?}");
            for text in [french, spanish] {
                assert!(text.chars().all(font_has), "{text:?}");
            }
        }
    }
}
