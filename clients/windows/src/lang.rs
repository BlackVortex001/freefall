//! The app's words in French when Windows is in French, in English otherwise.
//! The code thinks in English (it compares "Thinking", "Done: ..."); text is
//! translated only where it is shown. What has no line here stays in English.

use std::borrow::Cow;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::app;

static FRENCH: AtomicBool = AtomicBool::new(false);

pub fn set_french(on: bool) {
    FRENCH.store(on, Ordering::Relaxed);
}

/// `text` as shown. Never give it what the person or the model wrote.
pub fn tr(text: &str) -> Cow<'_, str> {
    if FRENCH.load(Ordering::Relaxed) {
        french(text)
    } else {
        text.into()
    }
}

pub fn french(text: &str) -> Cow<'_, str> {
    TABLE
        .iter()
        .find_map(|(en, fr)| Some(fill(fr, &captures(en, text)?)))
        .map_or(text.into(), Cow::Owned)
}

/// What stands at each `{}` of `pattern` in `text`, when the rest is the same.
fn captures<'a>(pattern: &str, text: &'a str) -> Option<Vec<&'a str>> {
    let mut parts = pattern.split("{}");
    let mut rest = text.strip_prefix(parts.next()?)?;
    let mut found = Vec::new();
    let mut parts = parts.peekable();
    while let Some(part) = parts.next() {
        let at = if parts.peek().is_none() {
            rest.len().checked_sub(part.len()).filter(|_| rest.ends_with(part))?
        } else {
            rest.find(part)?
        };
        found.push(&rest[..at]);
        rest = &rest[at + part.len()..];
    }
    rest.is_empty().then_some(found)
}

/// `{}` takes the next capture as it is, `{t}` translated too.
fn fill(template: &str, captures: &[&str]) -> String {
    let mut out = String::new();
    let mut pieces = template.split('{');
    out.push_str(pieces.next().unwrap_or_default());
    for (piece, found) in pieces.zip(captures) {
        match piece.strip_prefix("t}") {
            Some(after) => out.extend([&*french(found), after]),
            None => out.extend([*found, piece.strip_prefix('}').unwrap_or(piece)]),
        }
    }
    out
}

/// English, French. The first line that fits is used, so the vaguest are last.
const TABLE: &[(&str, &str)] = &[
    // Buttons, labels and menus.
    ("Dry-run", "Simulation"),
    ("Background", "Arrière-plan"),
    ("Drive (off)", "Drive (non)"),
    (
        "Plans only: nothing is clicked or typed.",
        "Prépare seulement : rien n'est cliqué ni tapé.",
    ),
    (
        "Works in one app with its own pointer; yours stays free.",
        "Agit dans une appli avec son pointeur ; le vôtre reste libre.",
    ),
    ("Explains and points, never acts.", "Explique et montre, n'agit jamais."),
    (
        "Uses your real mouse and keyboard. Touch them to pause it.",
        "Utilise vos souris et clavier. Touchez-les pour la pause.",
    ),
    ("Ask Freefall", "Demandez à Freefall"),
    ("Talk", "Parler"),
    ("Send", "Envoyer"),
    ("Stop", "Arrêter"),
    ("End Live", "Fin Live"),
    ("Settings", "Réglages"),
    ("Back", "Retour"),
    ("Save", "Enregistrer"),
    ("Continue with ChatGPT", "Continuer avec ChatGPT"),
    ("Cancel sign-in", "Annuler la connexion"),
    ("ChatGPT plan...", "Forfait ChatGPT..."),
    ("Manage usage", "Gérer l'utilisation"),
    ("Sign out", "Se déconnecter"),
    ("Model", "Modèle"),
    (
        "Pick one, type any vendor:model, or use your ChatGPT plan.",
        "Choisissez, tapez fournisseur:modèle, ou forfait ChatGPT.",
    ),
    (
        "Kept in Windows Credential Manager, given only to the brain.",
        "Gardée par Windows, donnée seulement au moteur.",
    ),
    (
        "Private mode: share and read only this app",
        "Mode privé : partager et lire seulement cette appli",
    ),
    (
        "For example notepad. Empty: Freefall sees the whole screen.",
        "Par exemple notepad. Vide : Freefall voit tout l'écran.",
    ),
    (
        "Allow Drive mode (real mouse and keyboard)",
        "Autoriser le mode Drive (vraie souris, vrai clavier)",
    ),
    (
        "Speak replies (Windows voice, on this computer)",
        "Lire les réponses (voix de Windows, sur ce PC)",
    ),
    ("You speak", "Vous parlez"),
    ("Pointer in Drive", "Pointeur (Drive)"),
    ("Live, per day", "Live, par jour"),
    ("Automatic", "Automatique"),
    ("Slow", "Lent"),
    ("Fast", "Rapide"),
    ("1 hour", "1 heure"),
    ("2 hours", "2 heures"),
    (
        "Your instructions, for every task",
        "Vos instructions, pour chaque tâche",
    ),
    (
        "Sent to the model's company. Freefall still asks before it acts.",
        "Envoyées au fournisseur du modèle. Freefall demande toujours.",
    ),
    ("Open Freefall", "Ouvrir Freefall"),
    ("Quit", "Quitter"),
    ("Cancel", "Annuler"),
    ("Allow for this task", "Autoriser pour cette tâche"),
    ("Now", "Maintenant"),
    ("Mute", "Couper le micro"),
    ("Unmute", "Rouvrir le micro"),
    ("Correct", "Corriger"),
    ("Resume", "Reprendre"),
    ("What should change?", "Que faut-il changer ?"),
    // The state line and the pill.
    ("Idle", "Prêt"),
    ("Ready", "Prêt"),
    ("Stopped", "Arrêté"),
    ("Starting", "Démarrage"),
    ("Thinking", "Réflexion"),
    ("Working", "En cours"),
    ("Waiting for you", "En attente de vous"),
    ("Paused", "En pause"),
    ("On hold", "En pause"),
    ("On hold until the mouse rests", "En pause jusqu'à l'arrêt de la souris"),
    ("Transcribing", "Transcription"),
    ("Listening…", "J'écoute…"),
    ("Wait: opening the microphone…", "Attendez : le micro s'ouvre…"),
    (
        "The microphone hears almost nothing. Speak closer, or raise its level in Windows Settings > System > Sound.",
        "Le micro n'entend presque rien. Parlez plus près, ou montez son niveau dans Paramètres Windows > Système > Son.",
    ),
    ("let go of the keys to send", "relâchez les touches pour envoyer"),
    ("Esc twice stops", "Échap deux fois arrête"),
    ("mic on", "micro ouvert"),
    ("mic off", "micro coupé"),
    ("mic closing", "coupure du micro"),
    ("Live: connecting…", "Live : connexion…"),
    ("Live: speak when you want", "Live : parlez quand vous voulez"),
    ("Live is on: just speak", "Live est actif : parlez"),
    (
        "Listening: press Talk again when you are done",
        "J'écoute : cliquez encore sur Parler pour finir",
    ),
    (
        "Listening: let go of the talk keys when you are done",
        "J'écoute : relâchez les touches pour finir",
    ),
    ("Connecting to the brain", "Connexion au moteur"),
    (
        "Connected to {}; sharing and reading only {}",
        "Connecté à {} ; partage et lit seulement {}",
    ),
    (
        "Connected to {}; sharing the full screen",
        "Connecté à {} ; partage tout l'écran",
    ),
    (
        "Idle. Screen goes to {} only while a task runs.",
        "Prêt. L'écran va à {t} seulement pendant une tâche.",
    ),
    ("no one (the offline demo)", "personne (la démo hors ligne)"),
    ("a model on this computer", "un modèle sur ce PC"),
    ("Using ChatGPT plan: {}", "Forfait ChatGPT : {}"),
    // Questions. Their meaning must not change: the person decides on them.
    (
        "in {} s. Choose Now to do it; otherwise Freefall does not.",
        "dans {} s. Cliquez sur Maintenant pour le faire ; sinon, Freefall ne le fait pas.",
    ),
    ("Type in a password field", "Écrire dans un champ de mot de passe"),
    ("Paste in a password field", "Coller dans un champ de mot de passe"),
    (
        "press return (the focused element is unknown)",
        "Appuyer sur Entrée (l'élément actif est inconnu)",
    ),
    (
        "press enter (the focused element is unknown)",
        "Appuyer sur Entrée (l'élément actif est inconnu)",
    ),
    (
        "press return (the focused element is {}, where Return may send)",
        "Appuyer sur Entrée (l'élément actif est {}, où Entrée peut envoyer)",
    ),
    (
        "press enter (the focused element is {}, where Return may send)",
        "Appuyer sur Entrée (l'élément actif est {}, où Entrée peut envoyer)",
    ),
    (
        app::LIVE_CONSENT,
        "Voix Live\n\n\
         Tant qu'elle est active, votre micro va à OpenAI en permanence, pas seulement quand vous demandez quelque chose. \
         Quand vous demandez quelque chose, le modèle choisi dans Réglages le fait, comme une tâche écrite, et reçoit votre écran.\n\n\
         La voix se paie avec votre clé API OpenAI, pas avec votre forfait ChatGPT. \
         Le coût s'affiche pendant l'utilisation. Elle s'arrête seule après 2 minutes de silence, à environ 1 $, \
         ou à la limite par jour des Réglages. « Couper le micro » ferme le micro.\n\n\
         Elle répond par écrit. Démarrer ?",
    ),
    (
        app::VOICE_OFFER,
        "Quelle voix ?\n\n\
         Oui : la voix sur ce PC. Elle est gratuite et ce que vous dites reste ici. Freefall la télécharge une fois (670 Mo).\n\n\
         Non : la voix OpenAI. Elle se paie avec votre clé API OpenAI.\n\n\
         Vous pouvez changer dans Réglages.",
    ),
    (
        app::LOCAL_CONSENT,
        "Voix Live sur ce PC\n\n\
         Tant qu'elle est active, ce PC écrit ce que le micro entend, et Freefall le fait comme si vous l'aviez tapé : \
         aussi ce que dit quelqu'un d'autre près de vous. « Couper le micro » ferme le micro. Dites « stop » pour arrêter la tâche.\n\n\
         Votre voix reste sur ce PC. Ce qui a été dit va, avec votre écran, au modèle choisi dans Réglages.\n\n\
         La voix de Windows lit les réponses, et le micro attend pendant ce temps. \
         Elle s'arrête seule après 2 minutes de silence. Démarrer ?",
    ),
    (
        "Freefall sends your screen and the text of the app you are using to {}, while it is running. Your voice stays on this PC. Press Esc twice to stop everything.",
        "Freefall envoie votre écran et le texte de l'appli que vous utilisez à {t}, pendant qu'il travaille. Votre voix reste sur ce PC. Appuyez deux fois sur Échap pour tout arrêter.",
    ),
    (
        "Freefall sends your screen, your voice and the text of the app you are using to {}, while it is running. Press Esc twice to stop everything.",
        "Freefall envoie votre écran, votre voix et le texte de l'appli que vous utilisez à {t}, pendant qu'il travaille. Appuyez deux fois sur Échap pour tout arrêter.",
    ),
    ("{}, and OpenAI for your voice", "{t}, et à OpenAI pour votre voix"),
    (
        "Drive mode uses your real mouse and keyboard, like a person. Touching the mouse or keyboard pauses it, and Esc twice stops everything. Allow it?",
        "Le mode Drive utilise votre vraie souris et votre vrai clavier, comme une personne. Toucher la souris ou le clavier le met en pause, et Échap deux fois arrête tout. L'autoriser ?",
    ),
    (
        "Freefall did not do it: the question does not fit on the screen.",
        "Freefall ne l'a pas fait : la question ne tient pas sur l'écran.",
    ),
    // The history: settings, keys and sign-in.
    (
        "Ask below, or hold {} to talk. Esc twice stops everything.",
        "Écrivez ci-dessous, ou maintenez {t} pour parler. Échap deux fois arrête tout.",
    ),
    ("Ctrl+Space", "Ctrl+Espace"),
    ("Ctrl+Shift+Space", "Ctrl+Maj+Espace"),
    ("Ctrl+Shift+F9", "Ctrl+Maj+F9"),
    (
        "{} is used by another program. To talk, hold {}.",
        "{t} est déjà pris par un autre programme. Pour parler, maintenez {t}.",
    ),
    ("To talk, hold {}.", "Pour parler, maintenez {t}."),
    (
        "Saved. To run it, say or type: run {}",
        "Enregistré. Pour la lancer, dites ou tapez : lance {}",
    ),
    (
        "Name this task to run it again",
        "Donnez un nom à cette tâche pour la relancer",
    ),
    ("For example: my music", "Exemple : ma musique"),
    ("Tasks", "Tâches"),
    ("Run", "Lancer"),
    ("Delete", "Supprimer"),
    ("No saved task yet", "Aucune tâche enregistrée"),
    ("Save the last task...", "Enregistrer la dernière tâche..."),
    (
        "Delete the saved task \"{}\"?",
        "Supprimer la tâche enregistrée « {} » ?",
    ),
    (
        "The task cannot be saved: {}",
        "La tâche n'a pas pu être enregistrée : {}",
    ),
    (
        "The task cannot be deleted: {}",
        "La tâche n'a pas pu être supprimée : {}",
    ),
    (
        "Type a name with letters, for example: my music",
        "Tapez un nom avec des lettres, par exemple : ma musique",
    ),
    (
        "This name is too long: 40 characters at most.",
        "Ce nom est trop long : 40 caractères au plus.",
    ),
    (
        "This name is already used. Type another one.",
        "Ce nom est déjà pris. Tapez-en un autre.",
    ),
    (
        "32 tasks are saved already. Delete one first, with the Tasks button.",
        "32 tâches sont déjà enregistrées. Supprimez-en une avec le bouton Tâches.",
    ),
    (
        "Not saved: this task seems to hold a password, a card number or a key.",
        "Non enregistrée : cette tâche semble contenir un mot de passe, un numéro de carte ou une clé.",
    ),
    ("Update", "Mettre à jour"),
    ("Downloading…", "Télécharge…"),
    ("Copy the log", "Copier le journal"),
    (
        "The end of the log is copied: paste it (Ctrl+V) to the person who helps you.\n\nIt has the times, the kinds of steps and the error codes. It has none of your requests, the replies or what was typed, no sound, no picture and no key.\n\nCopy it from here rather than the file: an older version may have written your requests there.\n\nThe whole log is here:\n{}",
        "La fin du journal est copiée : collez-la (Ctrl+V) à la personne qui vous aide.\n\nIl contient les temps, les types d'étapes et les codes d'erreur. Il ne contient ni vos demandes, ni les réponses, ni ce qui a été saisi, ni son, ni image, ni clé.\n\nCopiez-le d'ici plutôt que depuis le fichier : une ancienne version a pu y écrire vos demandes.\n\nLe journal complet est ici :\n{}",
    ),
    ("Keys to hold to talk", "Touches pour parler"),
    ("Updates at each start (GitHub)", "Mises à jour au démarrage (GitHub)"),
    ("Check now", "Chercher"),
    ("Checking…", "Recherche…"),
    ("Up to date", "À jour"),
    ("No answer", "Sans réponse"),
    ("Not installed", "Non installée"),
    (
        "Freefall {} is available: press Update to install it.",
        "Freefall {} est disponible : cliquez sur Mettre à jour pour l'installer.",
    ),
    (
        "The update is ready: press Update again when Freefall is idle.",
        "La mise à jour est prête : cliquez encore sur Mettre à jour quand Freefall ne fait rien.",
    ),
    (
        "Install Freefall {}?\n\nFreefall downloads it from GitHub, checks its signature and closes. Windows then asks for your permission and shows an unknown publisher: this app has no paid certificate.\n\nWhen it is installed, start Freefall again from the Start menu.",
        "Installer Freefall {} ?\n\nFreefall la télécharge depuis GitHub, vérifie sa signature et se ferme. Windows demande ensuite votre autorisation et affiche un éditeur inconnu : cette appli n'a pas de certificat payant.\n\nUne fois l'installation finie, relancez Freefall depuis le menu Démarrer.",
    ),
    (
        "the downloaded file changed on this computer, so it was not installed.",
        "le fichier téléchargé a changé sur ce PC, il n'a donc pas été installé.",
    ),
    (
        "The update check gave no answer.",
        "La recherche de mise à jour n'a pas répondu.",
    ),
    (
        "Could not reach GitHub. Check your connection and try again.",
        "GitHub est injoignable. Vérifiez votre connexion et réessayez.",
    ),
    (
        "GitHub did not answer within 10 seconds. Check your connection and try again.",
        "GitHub n'a pas répondu en 10 secondes. Vérifiez votre connexion et réessayez.",
    ),
    (
        "The download stopped early. Try again.",
        "Le téléchargement s'est arrêté trop tôt. Réessayez.",
    ),
    (
        "The update is not signed by Freefall's update key, so it was refused.",
        "La mise à jour n'est pas signée par la clé de Freefall : elle est refusée.",
    ),
    (
        "the talk keys (unavailable: another program has them)",
        "les touches pour parler (indisponibles : un autre programme les utilise)",
    ),
    (
        "Saved. The next ask uses these settings.",
        "Enregistré. La prochaine demande utilise ces réglages.",
    ),
    (
        "Drive is off: check \"Allow Drive mode\", then Save.",
        "Drive est désactivé : cochez « Autoriser le mode Drive », puis Enregistrer.",
    ),
    (
        "Voice on this PC, free (off: OpenAI)",
        "Voix sur ce PC, gratuite (sinon OpenAI)",
    ),
    (
        "The voice on this PC works only with Freefall's own brain. Quit any other Freefall brain.",
        "La voix sur ce PC ne marche qu'avec le cerveau de Freefall. Fermez tout autre cerveau Freefall.",
    ),
    ("Downloading the voice: {} %", "Téléchargement de la voix : {} %"),
    (
        "Downloading the voice for this PC (670 MB). You can go on meanwhile.",
        "Téléchargement de la voix pour ce PC (670 Mo). Vous pouvez continuer pendant ce temps.",
    ),
    (
        "The voice for this PC is still downloading.",
        "La voix pour ce PC est encore en cours de téléchargement.",
    ),
    (
        "The voice for this PC needs the installed Freefall.",
        "La voix pour ce PC demande Freefall installé.",
    ),
    (
        "The voice for this PC cannot be downloaded: {}",
        "La voix pour ce PC ne peut pas être téléchargée : {}",
    ),
    (
        "The voice for this PC was not downloaded. Try again.",
        "La voix pour ce PC n'a pas été téléchargée. Réessayez.",
    ),
    (
        "The voice for this PC did not load in two minutes. Restart Freefall and try again.",
        "La voix pour ce PC ne s'est pas chargée en deux minutes. Relancez Freefall et réessayez.",
    ),
    (
        "The speech model's site refused the download (HTTP {}). Try again later, or update Freefall.",
        "Le site du modèle de voix a refusé le téléchargement (HTTP {}). Réessayez plus tard, ou mettez Freefall à jour.",
    ),
    (
        "Download failed ({}). Check your connection and try again.",
        "Le téléchargement a échoué ({}). Vérifiez votre connexion et réessayez.",
    ),
    (
        "The voice for this PC is ready: press Live and speak.",
        "La voix pour ce PC est prête : cliquez sur Live et parlez.",
    ),
    (
        "Push to talk: your voice goes to OpenAI ({}) while you hold the talk keys.",
        "Parler : votre voix va à OpenAI ({}) tant que vous maintenez les touches.",
    ),
    ("Key: this model needs none", "Clé : ce modèle n'en a pas besoin"),
    (
        "{}: saved. Type a new one to replace it.",
        "{} : enregistrée. Tapez-en une autre pour la remplacer.",
    ),
    ("{}: not saved yet", "{} : pas encore enregistrée"),
    (
        "{} · OpenAI key, for speech only: {}",
        "{t} · clé OpenAI, pour la voix : {t}",
    ),
    ("saved", "enregistrée"),
    ("none", "aucune"),
    ("ChatGPT: not signed in", "ChatGPT : non connecté"),
    (
        "This model needs no key; the key was not saved.",
        "Ce modèle n'a pas besoin de clé ; elle n'a pas été enregistrée.",
    ),
    (
        "Key saved as {} in Credential Manager.",
        "Clé enregistrée sous {} dans le Gestionnaire d'identification de Windows.",
    ),
    (
        "ChatGPT sign-in needs the installed Freefall.",
        "La connexion ChatGPT demande Freefall installé.",
    ),
    (
        "ChatGPT sign-in cannot start: {}",
        "La connexion ChatGPT ne peut pas démarrer : {}",
    ),
    ("ChatGPT sign-in was cancelled.", "Connexion ChatGPT annulée."),
    (
        "ChatGPT sign-in: no answer from the browser. Try again.",
        "Connexion ChatGPT : pas de réponse du navigateur. Réessayez.",
    ),
    (
        "ChatGPT sign-in: use of your ChatGPT plan was not allowed. Try again and allow it.",
        "Connexion ChatGPT : l'utilisation de votre forfait n'a pas été autorisée. Réessayez et autorisez-la.",
    ),
    (
        "Signed in with ChatGPT. Save in Settings to use it.",
        "Connecté à ChatGPT. Enregistrez dans Réglages pour l'utiliser.",
    ),
    (
        "Signed in with ChatGPT. Tasks use {}.",
        "Connecté à ChatGPT. Les tâches utilisent {}.",
    ),
    (
        "Signed in with ChatGPT, but its models could not be listed: {}",
        "Connecté à ChatGPT, mais ses modèles n'ont pas pu être listés : {}",
    ),
    (
        "Signed out here, but OpenAI did not confirm it: disconnect Freefall in ChatGPT's settings too.",
        "Déconnecté ici, mais OpenAI ne l'a pas confirmé : déconnectez aussi Freefall dans les paramètres de ChatGPT.",
    ),
    (
        "You're using your ChatGPT plan.\n\nEligible usage in this app uses your ChatGPT plan. Manage usage in your ChatGPT settings.\n\nVoice is not part of the plan: it needs an OpenAI key, or the voice on this PC (Settings).",
        "Vous utilisez votre forfait ChatGPT.\n\nL'utilisation éligible dans cette appli compte dans votre forfait ChatGPT. Gérez-la dans les paramètres de ChatGPT.\n\nLa voix n'est pas comprise dans le forfait : il faut une clé OpenAI, ou la voix sur ce PC (Réglages).",
    ),
    // Voice.
    (
        "Talk again: nothing was recorded yet.",
        "Parlez de nouveau : rien n'a encore été enregistré.",
    ),
    (
        "Live voice needs an OpenAI API key: a ChatGPT plan has no voice. Add the key in Settings.",
        "La voix Live demande une clé API OpenAI : le forfait ChatGPT n'a pas la voix. Ajoutez la clé dans Réglages.",
    ),
    (
        app::STILL_TALKING,
        "Votre dernière phrase est encore en cours d'envoi : relancez Live dans un instant.",
    ),
    (
        "live session closed",
        "La voix Live a été coupée : ce qu'elle faisait est arrêté. Vérifiez l'écran, puis relancez Live.",
    ),
    (
        "On hold. What should I change?",
        "Je suis en pause. Que dois-je modifier ?",
    ),
    (
        app::LIVE_DAY_OVER,
        "La voix Live a atteint sa limite du jour. Vous pouvez la changer dans Réglages.",
    ),
    ("Live ended: it reached ${}.", "Live terminé : il a atteint {} $."),
    (
        "Live ended: 2 minutes of silence.",
        "Live terminé : 2 minutes de silence.",
    ),
    ("Live voice is off.", "La voix Live est arrêtée."),
    (
        "Live voice is off. It cost about ${}, without the model of your tasks.",
        "La voix Live est arrêtée. Elle a coûté environ {} $, sans le modèle de vos tâches.",
    ),
    ("Live: OpenAI said {}", "Live : OpenAI a répondu {}"),
    (
        "Live opens apps only in Drive mode, with Private mode empty. Choose Drive above, then start Live again.",
        "Live n'ouvre des applis qu'en mode Drive, avec le Mode privé vide. Choisissez Drive en haut, puis relancez Live.",
    ),
    ("Live: act: {}", "Live : l'action a échoué : {t}"),
    ("Live: find: {}", "Live : {t}"),
    ("could not find {} on screen", "{} est introuvable à l'écran"),
    (
        "the picture of the screen is black: another program may block it",
        "l'image de l'écran est noire : un autre programme la bloque peut-être (antivirus ?)",
    ),
    (
        "{}. Check Settings > Privacy > Microphone.",
        "{t}. Vérifiez Paramètres > Confidentialité et sécurité > Microphone.",
    ),
    ("microphone: no microphone: {}", "aucun micro : {}"),
    ("microphone: {}", "micro : {}"),
    ("No speech heard", "Aucune parole entendue"),
    (
        "No audio: hold the talk keys",
        "Aucun son : maintenez les touches pour parler",
    ),
    (
        "Still transcribing, try again",
        "Transcription encore en cours, réessayez",
    ),
    (
        "No speech key. See Settings.",
        "Pas de clé pour la voix. Voir Réglages.",
    ),
    (
        "Speech service timed out. Try again.",
        "Le service vocal n'a pas répondu à temps. Réessayez.",
    ),
    ("Cannot reach the speech service.", "Service vocal injoignable."),
    (
        "Speech service connection failed.",
        "La connexion au service vocal a échoué.",
    ),
    ("Transcription failed ({}).", "La transcription a échoué ({})."),
    (
        "Transcription failed. Try typing.",
        "La transcription a échoué. Essayez d'écrire.",
    ),
    (
        "Speech recognized. Task did not start.",
        "Parole reconnue, mais la tâche n'a pas démarré.",
    ),
    (
        "Heard stop. Could not stop the task.",
        "« Stop » entendu, mais la tâche n'a pas pu être arrêtée.",
    ),
    (
        "Over {} s. Say it in parts.",
        "Plus de {} s. Dites-le en plusieurs fois.",
    ),
    (
        "Too long ({} s). Say it in parts.",
        "Trop long ({} s). Dites-le en plusieurs fois.",
    ),
    // Why something did not run.
    (
        "Freefall cannot run anything: restart it (Quit is in the icon's menu).",
        "Freefall ne peut rien lancer : redémarrez-le (Quitter est dans le menu de l'icône).",
    ),
    (
        "Esc twice is not available ({}), so nothing runs.",
        "Échap deux fois n'est pas disponible ({}), donc rien ne se lance.",
    ),
    (
        "An older Freefall is still open. Quit it from its icon near the clock, then start Freefall again.",
        "Un ancien Freefall est encore ouvert. Quittez-le par son icône près de l'horloge, puis relancez Freefall.",
    ),
    (
        "brain not verified: this app did not start the brain. Quit any other Freefall brain to let the app start its own.",
        "moteur non vérifié : cette appli ne l'a pas démarré. Quittez tout autre moteur Freefall pour qu'elle démarre le sien.",
    ),
    (
        "The app you were using has closed.",
        "L'appli que vous utilisiez est fermée.",
    ),
    (
        "no visible window of an app named \"{}\"; start it first",
        "aucune fenêtre visible de « {} » ; ouvrez-la d'abord",
    ),
    (
        "Background works in the app you are using: click that app, then ask again with the talk keys, or set an app for Private mode.",
        "Arrière-plan agit dans l'appli que vous utilisez : cliquez dans cette appli, puis redemandez avec les touches pour parler, ou choisissez une appli pour le mode privé.",
    ),
    ("cannot reach the brain: {}", "moteur injoignable : {}"),
    (
        "Freefall's brain stopped answering, so its session ended. Try again.",
        "Le moteur de Freefall ne répondait plus : sa session est terminée. Réessayez.",
    ),
    ("brain closed the session: {}", "le moteur a fermé la session : {}"),
    ("brain closed the session", "le moteur a fermé la session"),
    (
        "No key for {}. Run setx {} <your key> in a terminal, then start Freefall again.",
        "Pas de clé pour {}. Ajoutez-la dans Réglages.",
    ),
    (
        "The Demo model is scripted and runs in dry-run only. Switch to Dry-run, or pick a real model for Background or Drive.",
        "Le modèle de démo suit un script et ne marche qu'en Simulation. Passez en Simulation, ou choisissez un vrai modèle.",
    ),
    ("Esc pressed twice", "Échap appuyé deux fois"),
    (
        "the same actions kept repeating without progress",
        "les mêmes actions se répétaient sans avancer",
    ),
    (
        "every planned line was refused for several turns, so nothing ran (for example a system shortcut, which Background and Private mode never send)",
        "chaque action prévue a été refusée plusieurs fois, donc rien n'a été fait (par exemple un raccourci système, que les modes Arrière-plan et privé n'envoient jamais)",
    ),
    (
        "Stopped after {} turns without finishing",
        "Arrêté après {} étapes sans avoir fini",
    ),
    (
        "Stopped after {} turn without finishing",
        "Arrêté après {} étape sans avoir fini",
    ),
    ("Task exceeded its time limit", "La tâche a dépassé sa limite de temps"),
    (
        "Paused for {} minutes, so the task stopped",
        "En pause depuis {} minutes : la tâche est arrêtée",
    ),
    (
        "Task ended without verification: {}",
        "Tâche terminée sans vérification : {}",
    ),
    ("Task ended without verification", "Tâche terminée sans vérification"),
    ("Model call failed ({}): {}", "L'appel au modèle a échoué ({}) : {}"),
    ("Model call failed ({})", "L'appel au modèle a échoué ({})"),
    ("Task failed: {}", "La tâche a échoué : {}"),
    ("Task failed", "La tâche a échoué"),
    ("Task stopped: {}", "Tâche arrêtée : {t}"),
    ("Task stopped", "Tâche arrêtée"),
    (
        "command failed or denied: {} ({})",
        "action échouée ou refusée : {} ({t})",
    ),
    ("the safety check said no", "le contrôle de sécurité a dit non"),
    ("no fresh frame", "pas de nouvelle image de l'écran"),
    ("bad_command: {}", "{t}"),
    ("interrupted by the user", "interrompu par vous"),
    (
        "the person did not agree to open this link",
        "vous n'avez pas accepté d'ouvrir ce lien",
    ),
    (
        "the person did not agree to type in a password field",
        "vous n'avez pas accepté la saisie dans un champ de mot de passe",
    ),
    (
        "the person did not agree to paste in a password field",
        "vous n'avez pas accepté le collage dans un champ de mot de passe",
    ),
    (
        "music and volume keys need drive mode on Windows",
        "les touches de musique et de volume demandent le mode Drive",
    ),
    (
        "no Start menu app is named \"{}\"",
        "aucune appli du menu Démarrer ne s'appelle « {} »",
    ),
    (
        "several Start menu apps match \"{}\": {}; open one by its full name",
        "plusieurs applis du menu Démarrer correspondent à « {} » : {} ; donnez le nom complet",
    ),
    ("“{}” did not run: {}", "« {} » n'a pas été fait : {t}"),
    ("no app or folder by that name", "aucune appli ni dossier de ce nom"),
    ("blocked by the safety gate", "bloqué par le contrôle de sécurité"),
    (
        "Guide mode never acts; switch to Background or Drive to run it",
        "le mode Guide n'agit jamais ; passez en Arrière-plan ou en Drive",
    ),
    // The vaguest.
    ("Done: {}", "Terminé : {}"),
    (
        "Partly done: {}. Not on screen: {}. Could not be checked: {}.",
        "Partiellement terminé : {}. Pas à l'écran : {}. Impossible à vérifier : {}.",
    ),
    (
        "Partly done: {}. Not on screen: {}.",
        "Partiellement terminé : {}. Pas à l'écran : {}.",
    ),
    (
        "Not verified: {}. Not on screen: {}. Could not be checked: {}.",
        "Non vérifié : {}. Pas à l'écran : {}. Impossible à vérifier : {}.",
    ),
    (
        "Not verified: {}. Not on screen: {}.",
        "Non vérifié : {}. Pas à l'écran : {}.",
    ),
    (
        "Not verified: {}. Could not be checked: {}.",
        "Non vérifié : {}. Impossible à vérifier : {}.",
    ),
    ("Not verified: {}", "Non vérifié : {}"),
    ("Waiting for you: {}", "En attente de ta réponse : {}"),
    ("Answer: {}", "Réponse : {}"),
    (
        "Still working: nothing is checked yet",
        "Toujours en cours : rien n'est encore vérifié",
    ),
    ("Blocked: {}", "Bloqué : {t}"),
    ("Stopped before any action", "Arrêté avant toute action"),
    ("Stopped. Last step sent: {}", "Arrêté. Dernière étape envoyée : {t}"),
    ("typed text", "texte saisi"),
    ("pressed a key", "touche envoyée"),
    ("opened an app or a page", "ouverture d'une appli ou d'une page"),
    ("scrolled", "défilement"),
    ("dragged", "glisser"),
    ("clicked", "clic"),
    ("Stopped: {}", "Arrêté : {t}"),
    ("Update: {}", "Mise à jour : {t}"),
    ("Error: {}", "Erreur : {t}"),
    ("LocalSpeechError: {}", "{t}"), // why Live did not start
    ("Open {}", "Ouvrir {}"),
    ("mic on · {}", "micro ouvert · {t}"),
    ("mic off · {}", "micro coupé · {t}"),
    ("mic closing · {}", "coupure du micro · {t}"),
    ("{} · Esc twice stops", "{t} · Échap deux fois arrête"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_translated_around_what_it_names() {
        for (en, fr) in [
            ("Thinking", "Réflexion"),
            ("Done: open youtube (3 s)", "Terminé : open youtube (3 s)"),
            (
                "Stopped: command failed or denied: open (bad_command: the person did not agree to open this link)",
                "Arrêté : action échouée ou refusée : open (vous n'avez pas accepté d'ouvrir ce lien)",
            ),
            (
                "Not verified: J'ai saisi les chiffres. Could not be checked: A4 = 60.",
                "Non vérifié : J'ai saisi les chiffres. Impossible à vérifier : A4 = 60.",
            ),
            (
                "Blocked: Task exceeded its time limit",
                "Bloqué : La tâche a dépassé sa limite de temps",
            ),
            (
                "Stopped. Last step sent: typed text",
                "Arrêté. Dernière étape envoyée : texte saisi",
            ),
            ("Error: No speech heard", "Erreur : Aucune parole entendue"),
            (
                "LocalSpeechError: The voice for this PC did not load in two minutes. Restart Freefall and try again.",
                "La voix pour ce PC ne s'est pas chargée en deux minutes. Relancez Freefall et réessayez.",
            ),
            ("mic on · Esc twice stops", "micro ouvert · Échap deux fois arrête"),
            ("mic off · $0.12", "micro coupé · $0.12"),
            ("Open https://a.b/?x={t}&y={}", "Ouvrir https://a.b/?x={t}&y={}"),
            ("something new", "something new"),
        ] {
            assert_eq!(french(en), fr);
        }
        assert!(french(&app::disclosure("OpenAI")).contains("à OpenAI, pendant"));
        assert!(
            french(&app::disclosure("a model on this computer, and OpenAI for your voice"))
                .contains("à un modèle sur ce PC, et à OpenAI pour votre voix, pendant")
        );
    }

    #[test]
    fn each_line_is_reached_and_keeps_what_it_names() {
        for (en, fr) in TABLE {
            let (holes, kept) = (en.matches("{}").count(), fr.matches('{').count());
            // The setx advice is for a terminal: its variable is left out.
            assert!(holes == kept || en.contains("setx"), "{en}");
            let sample = en.replace("{}", "7");
            let expected = fr.replace("{t}", "7").replace("{}", "7");
            assert_eq!(french(&sample), expected, "an earlier line takes {en}");
        }
    }

    /// A text changed in the code and not here would quietly show in English.
    #[test]
    fn each_line_is_still_said_somewhere() {
        fn read(dir: &std::path::Path, all: &mut String) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    read(&p, all);
                } else if p.extension().is_some_and(|x| x == "rs" || x == "py") && !p.ends_with("lang.rs") {
                    all.push_str(&std::fs::read_to_string(&p).unwrap());
                }
            }
        }
        let here = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut code = String::new();
        for dir in ["src", "../core/src", "../../src/freefall"] {
            read(&here.join(dir), &mut code);
        }
        // Strings written over several lines, in Rust and in Python, are one.
        let mut joined = String::new();
        for line in code.lines().map(str::trim) {
            if let Some(open) = joined.strip_suffix('\\') {
                joined.truncate(open.len());
            } else if joined.ends_with('"') && (line.starts_with('"') || line.starts_with("f\"")) {
                joined.pop();
                joined.push_str(line.trim_start_matches('f').trim_start_matches('"'));
                continue;
            }
            joined.push_str(line);
        }
        // Pieces the code puts together only when it says them.
        const JOINED_WHEN_SAID: [&str; 11] = [
            "LocalSpeechError: ",
            ". Could not be checked: ",
            "Live: act: ",
            "Live: find: ",
            "microphone: no microphone: ",
            " turns without finishing",
            " turn without finishing",
            "Task ended without verification: ",
            "Task stopped: ",
            "mic off · ",
            "mic closing · ",
        ];
        let mut gone = Vec::new();
        for (en, _) in TABLE {
            let said = en.replace('\n', "\\n").replace('"', "\\\"");
            // The brain joins the key and what follows it.
            let said = said
                .trim_start_matches("press enter ")
                .trim_start_matches("press return ");
            let piece = said.split("{}").max_by_key(|p| p.len()).unwrap();
            if !joined.contains(piece) && !JOINED_WHEN_SAID.contains(&piece) {
                gone.push(piece.to_string());
            }
        }
        assert!(gone.is_empty(), "no longer said: {gone:#?}");
    }
}
