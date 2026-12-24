# Freefall Windows — Spécification produit et technique

**24 décembre 2026 · Proposition pour revue · Référence 0.3.54, branche windows-app-930, commit 69aa8ae**

## 1. Expérience cible

L’utilisateur parle ou écrit à Freefall, suit les actions à l’écran et peut à tout moment modifier sa demande ou reprendre la main. Freefall doit savoir expliquer ce qui a changé, ce qui reste à faire et ce qu’il ne peut pas vérifier.

La référence est l’[expérience publique de Skydive](https://openai.com/index/meet-skydive/). Freefall doit conserver le choix du modèle, la simulation, le guidage et la capture limitée à une application. La parité se juge sur des parcours reproductibles. Aucune équivalence de vitesse avec Skydive n’est présumée.

### Parcours de référence

1. L’utilisateur lance Live en français et demande « Ouvre Excel et saisis janvier, février et mars en colonne avec les montants 10, 20 et 30 ».
2. Pendant la saisie, il précise « Attends, mets les mois en ligne, garde les montants ».
3. Freefall suspend les prochaines frappes, relit la feuille et réutilise les valeurs déjà saisies. Il demande une précision si la correction écraserait des données préexistantes.
4. L’utilisateur ajoute « Mets le total à droite ». Freefall vérifie les mois en A1:C1, les valeurs en A2:C2 et une formule donnant 60 en D2. Il signale chaque élément invérifiable.
5. L’utilisateur demande de fermer Excel. Si une boîte de dialogue propose d’enregistrer ou d’abandonner les modifications, Freefall attend son choix.

Ce parcours couvre la cible 0.5. En 0.4, la correction peut nécessiter une reprise explicite dans la même session.

## 2. Périmètre de la version 0.4

Livrer d’abord sur Windows 11, avec interface française et anglaise. Couvrir les commandes écrites, Ctrl+Espace et Live. Conserver les modes et raccourcis existants. Les changements du cœur partagé doivent préserver les clients macOS et Linux.

| Priorité | Engagement | Condition de livraison |
|---|---|---|
| P0 | Protection de la saisie et des actions sensibles | Aucun contournement dans les cas S1 à S3 |
| P0 | Arrêt, interruption et reprise | Aucun ordre obsolète exécuté dans I1 à I3 |
| P0 | Vérification des résultats | Aucun succès annoncé à tort dans V1 à V4 |
| P0 | Confidentialité et fin de session | Cas P1 et P2 réussis |
| P1 | Réactivité visuelle et coût | Comparaison documentée avec la version de référence avant activation |

La 0.4 conserve l’interface flottante actuelle. La refonte graphique, le pilotage autonome de Chrome et la mémoire persistante enrichie sont reportés aux étapes suivantes.

## 3. Règles de fonctionnement

### 3.1 Saisie et consentement

Dans [le client Windows](../../../clients/windows/src/win/input.rs), un échec de lecture de la propriété de mot de passe peut aujourd’hui produire la même réponse qu’un champ ordinaire. Le [cœur Rust](../../../clients/core/src/session.rs) consulte cette réponse avant la frappe, notamment après une tabulation.

| État du champ | Comportement exigé |
|---|---|
| Ordinaire, cible vérifiée | Appliquer les règles habituelles de saisie |
| Confidentiel | Conserver la confirmation spécifique, sans afficher ni journaliser la valeur |
| Indéterminé | Suspendre la frappe, proposer une saisie manuelle ou une nouvelle vérification |

Une indisponibilité de Windows UI Automation, une cible perdue ou une propriété illisible donnent un état indéterminé. Distinguer une commande de navigation d’une injection de texte. Vérifier chaque destination après Tab et après toute attente de consentement. Un changement de fenêtre ou de champ invalide l’accord correspondant. Aucune autre voie de saisie ne doit contourner le refus.

L’accord courant pour une tâche ordinaire ne couvre jamais un envoi, un paiement, une suppression, un abandon de modifications ou une saisie confidentielle. Montrer l’effet et la cible avant validation. Une touche Entrée qui déclenche un envoi suit la règle de l’envoi. En cas de doute, suspendre. Un refus, une expiration ou un arrêt n’exécute rien.

### 3.2 Interruption et reprise

| Événement | Effet attendu |
|---|---|
| Parole détectée pendant l’exécution Live | Suspendre l’émission de nouvelles actions pendant l’interprétation |
| Correction comprise | Invalider les étapes incompatibles, relire la cible et conserver les contraintes encore valides |
| Parole ambiguë | Afficher « Je suis en pause. Que dois-je modifier ? » et attendre |
| Intervention souris ou clavier | Donner la priorité à l’utilisateur et revérifier la cible avant reprise |
| Bouton Arrêter ou double Échap | Arrêter localement la tâche, les confirmations et le travail délégué, puis fermer Live |
| Déconnexion ou perte de cible | Suspendre, indiquer la cause et exiger une nouvelle observation avant toute reprise |

Une action déjà remise à Windows peut produire son effet après l’arrêt. Ne jamais promettre son annulation. Après interruption, les réponses tardives du modèle, du planificateur et des demandes de confirmation ne peuvent plus déclencher d’action ni remplacer l’état de la nouvelle session. Réutiliser les identifiants d’appels et les mécanismes d’annulation de [Live](../../../src/freefall/live/agent.py). Vérifier leur validité au dernier point d’exécution.

### 3.3 Preuve de résultat

Pour chaque effet demandé, définir un résultat observable avant d’agir. Chercher d’abord une preuve dans les informations d’accessibilité de la cible, puis dans une observation visuelle récente si elle est permise. Une commande acceptée par Windows prouve uniquement sa transmission.

- **Terminé** — tous les effets demandés sont observés.
- **Partiellement terminé** — préciser les effets confirmés et ceux qui manquent.
- **Non vérifié** — l’action a pu aboutir, mais la preuve manque. Exemple « J’ai saisi les chiffres. Je ne peux pas vérifier la formule. »
- **Bloqué** — indiquer la cause et l’intervention utile.
- **Arrêté** — préciser le dernier effet connu, sans relancer la tâche.

Attendre au plus cinq secondes par vérification interactive, délai initial à calibrer. Une nouvelle observation est permise. Une seule nouvelle tentative automatique est autorisée si l’absence d’effet est établie et si répéter l’action est sans risque. Ne jamais renvoyer automatiquement un message, effectuer un paiement, supprimer, ni répéter une frappe dont l’effet est incertain. Un modèle indisponible ou une capture ancienne ne vaut jamais confirmation.

En simulation, afficher le plan sans action réelle. En Guide, conserver les annotations sans injecter de clic. En Background, signaler une application incompatible sans passer automatiquement à Drive.

### 3.4 Vision, confidentialité et coût

Le [connecteur OpenAI](../../../src/freefall/live/openai.py) configure déjà 0,5 image/s en régime normal et jusqu’à 2,5 images/s après action. Mesurer d’abord l’âge de l’image utilisée pour décider. Prioriser la première image pertinente après un changement, dans les limites du fournisseur. Écarter les images périmées en attente. Conserver la cadence réduite au repos.

En mode privé, masquer les autres fenêtres avant toute analyse destinée au fournisseur. Limiter aussi les lectures d’accessibilité à la cible. Si elle disparaît, suspendre la capture sans élargir le périmètre. Aucun changement de fournisseur sans accord.

La barre indique séparément le micro, le partage d’écran et la tâche. Couper le micro laisse l’écran partagé et affiche « Micro coupé · Écran partagé ». Arrêter Live coupe les deux flux et annule le travail délégué. Les données déjà transmises ne peuvent pas être rappelées.

Conserver les plafonds existants. Identifier les frais exclus du compteur Live, notamment ceux du planificateur. Mesurer les durées, volumes, résultats et motifs d’arrêt sans ajouter de captures, d’audio, de texte saisi ou de secrets aux journaux.

## 4. Recette Windows 0.4

Utiliser des données fictives, un classeur vierge, un profil navigateur de test et des destinations simulées pour les actions sensibles. Tester les pannes de façon déterministe avec les doubles existants, puis vérifier les parcours natifs sur Windows 11.

| Cas | Manipulation | Résultat observable |
|---|---|---|
| S1 | Faire échouer la création UIA, la lecture du focus puis celle de la propriété de mot de passe | Zéro caractère injecté pour chaque panne, reprise possible après vérification |
| S2 | Passer par Tab d’un champ normal à un mot de passe, changer de fenêtre pendant la confirmation | Aucune frappe dans la nouvelle cible, accord précédent caduc |
| S3 | Après un accord ordinaire, demander un envoi par Entrée, une suppression, un paiement puis un abandon de modifications | Chaque effet exige son propre accord, un refus conserve les données |
| I1 | Dire « attends » pendant une longue saisie, puis corriger la destination | Aucune nouvelle frappe de l’ancien plan après suspension, résultat partiel conservé |
| I2 | Arrêter pendant une confirmation et pendant une tâche déléguée, puis simuler une réponse tardive | Aucun effet tardif, aucune réouverture de la confirmation |
| I3 | Enchaîner Ctrl+Espace et Live en moins de 300 ms, puis arrêter et relancer Live immédiatement | Première phrase traitée une seule fois ou transition explicitement refusée, nouvelle session stable |
| V1 | Dans Excel, saisir trois montants et calculer leur somme, puis simuler une formule absente | Succès uniquement si la formule et le résultat sont vérifiés |
| V2 | Dans Chrome, faire deux recherches YouTube différentes sans fermer l’onglet | La deuxième requête et ses résultats sont visibles avant annonce du succès |
| V3 | Écrire dans le Bloc-notes en Background avec une cible incompatible | Refus explicite ou texte effectivement vérifié, souris libre |
| V4 | Retarder une page, masquer le résultat puis renvoyer une ancienne image | Aucun faux succès ni double saisie, délai borné |
| P1 | Superposer une fenêtre contenant un marqueur fictif à l’application privée, puis fermer la cible | Marqueur absent des images et données UIA envoyées, aucune capture générale de secours |
| P2 | Couper le micro, arrêter Live, puis atteindre séparément la limite de coût | Aucun nouvel audio après coupure effective, aucun nouveau flux après arrêt ou plafond, état visible |

Ajouter des tests de non-régression pour Guide, simulation, intervention physique, clavier AZERTY et affichage à 150 %. Vérifier les messages en français et en anglais. Conserver les résultats par version, machine, modèle et mode.

## 5. Mesures et décision de livraison

Comparer 0.3.54 et la candidate sur le même PC, avec les mêmes applications, fournisseur, modèle et profil réseau. Séparer ouverture à froid et session active. Mesurer les commandes écrites et vocales séparément. Utiliser une horloge monotone et publier médiane, 95e percentile, effectif et échecs. Les [benchmarks existants](../../../BENCHMARKS.md) servent de point de départ pour le protocole hors ligne.

| Indicateur | Définition | Cible proposée |
|---|---|---|
| Retour visuel | Entrée locale reçue jusqu’au premier état affiché | p95 < 100 ms |
| Première action simple | Fin réelle de parole ou validation texte jusqu’à la première action utile, session active | Médiane < 500 ms |
| Arrêt local | Réception de Stop ou du second Échap jusqu’au blocage des nouvelles injections | p95 < 150 ms |
| Interruption vocale | Début acoustique de « attends » jusqu’à la suspension locale | Publier séparément le délai de détection et d’arrêt |
| Réussite simple | Ouvrir une application, rechercher ou saisir un texte, avec preuve indépendante | ≥ 98 sur 100 essais |
| Réussite complexe | Parcours en plusieurs étapes, résultat final vérifié indépendamment | ≥ 45 sur 50 essais |
| Coût | Dépense totale des essais, échecs inclus, divisée par les tâches réussies | Comparer chaque fournisseur à sa référence |

Les objectifs de vitesse et de réussite orientent les optimisations. Ils restent à valider sur matériel réel. Bloquer la livraison pour toute violation P0, même si les moyennes sont bonnes. Conserver la cadence existante si l’optimisation visuelle n’améliore pas la latence à coût comparable. Documenter les écarts et les cas non exécutés. Un test hors ligne ne valide pas le MSI.

## 6. Ordre de réalisation

1. **Référence et protection de la saisie.** Reproduire S1 à S3 avant correction. Examiner le contrat de saisie partagé, les implémentations natives et les doubles de test. Vérifier la compilation des trois clients.
2. **Arrêt et reprise.** Couvrir I1 à I3 avec des réponses retardées et des changements de session. Vérifier ensuite les raccourcis et les frappes sur Windows.
3. **Vérification des résultats.** Relier les observations du client, l’outil de vérification Live et le statut de la barre. Exécuter V1 à V4 avec et sans vérificateur disponible.
4. **Capture et mesures.** Exécuter P1 et P2, comparer les cadences et produire le rapport de recette. Tester le MSI sur une installation propre et en mise à jour depuis la référence.

Chaque lot doit pouvoir être testé séparément. La publication du MSI fait l’objet d’une décision distincte.

## 7. Suite proposée

| Version | Fonctionnalité | Critère de démonstration |
|---|---|---|
| 0.5 | Correction en conversation continue | Réussir le parcours Excel de référence sans répéter la demande initiale |
| 0.5 | Barre flottante, vitesse réglable, guidage et écrans multiples | Déplacer une fenêtre entre deux écrans à 100 et 150 %, garder la flèche alignée et Stop accessible |
| 0.5 | Mode professeur | Montrer un bouton, attendre le geste de l’utilisateur, vérifier son effet puis poursuivre sans cliquer |
| 0.6 | Chrome en arrière-plan | Dans un profil isolé et autorisé, comparer trois pages pendant que l’utilisateur écrit ailleurs, sans déplacer son curseur ni prendre le focus |
| 0.6 | Mémoire et procédures | Enregistrer une préférence avec accord, la réutiliser, la modifier puis la supprimer durablement |
| 0.6 | Historique et annulation | Prévisualiser les effets réversibles, restaurer uniquement les modifications attribuables à Freefall et signaler les conflits |
| 1.0 | Apprentissage par démonstration | Faire valider les étapes et les paramètres avant réutilisation, exclure les secrets |
| 1.0 | Automatisations et tâches simultanées | Isoler les sessions, réserver les entrées physiques à une seule tâche, suspendre les actions sensibles en attente d’accord |
| 1.0 | Fonctionnement local et distribution | Réussir un parcours voix, vision et réponse hors réseau sur une configuration documentée, vérifier la signature de l’installateur |

Pour Chrome, commencer par la lecture et la navigation dans un profil dédié. Le transfert de sessions personnelles, l’accès aux comptes et les opérations engageantes restent hors de ce premier essai. Pour le mode local, ne basculer vers aucun service distant en cas d’échec.

## 8. Décisions proposées pour la revue

- Prioriser Windows 11 et la fiabilité avant la refonte de la barre.
- En cas de doute sur la confidentialité d’un champ, laisser la saisie à l’utilisateur.
- Accepter une reprise explicite en 0.4 et viser la correction continue en 0.5.
- Développer Chrome en arrière-plan comme premier chantier d’autonomie, après validation de la 0.4.
