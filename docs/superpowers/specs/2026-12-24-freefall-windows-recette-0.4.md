# Freefall Windows 0.4 — Rapport de recette

État au 24 décembre 2026, branche `windows-app-930`. Spécifications : [conception](2026-12-24-freefall-windows-design.md), [lot 5](2026-12-24-freefall-windows-lot-5.md).

**La candidate n'est pas encore validée.** Les protections passent leurs tests automatiques. Aucun essai avec un vrai modèle, une vraie voix et de vraies applications n'a été fait sur cette version. Aucune mesure de vitesse ou de réussite n'existe donc pour elle.

## Candidate

| Élément | Valeur |
|---|---|
| SHA complet | `ef92e6bc08d1bff0a0747fbe00de34da6d6ccb01` |
| Exécution GitHub | [51683526139](https://github.com/BlackVortex001/freefall/actions/runs/51683526139) |
| Tests de bout en bout du même SHA | 6 réussis sur 6, aucun ignoré |
| Version | 0.3.66 |
| SHA-256 du MSI | `6e70a8e5acb74087d6b5c25a8ecd06ea4c57b2a4a02101200e991d40225f7a37` |

La CI écrit ces valeurs dans le résumé de l’exécution. Elle ne produit aucun MSI si un test de bout en bout manque, est ignoré ou échoue.

## Résultats par cas

« Hors ligne » : doubles de test, sans modèle ni bureau Windows. « Windows CI » : vrai bureau Windows Server de GitHub, sans modèle. « PC » : Windows 11 de l'utilisateur.

| Cas | Hors ligne | Windows CI | PC | Reste à voir |
|---|---|---|---|---|
| S1 panne de lecture du champ | Réussi | Champ mot de passe et application figée : réussi | Non exécuté | Champs de Chrome |
| S2 Tab et changement de fenêtre | Réussi | Non exécuté | Non exécuté | Tab lent dans un vrai formulaire |
| S3 un accord par effet sensible | Réussi | Non exécuté | Non exécuté | Dialogue du Bloc-notes et d'Excel en français |
| I1 « attends » pendant une saisie | Réussi | Non exécuté | Non exécuté | Délai réel de détection de la voix |
| I2 arrêt pendant une question, réponse tardive | Réussi | Non exécuté | Non exécuté | — |
| I3 Ctrl+Espace puis Live, relance immédiate | Partiel : relance de Live | Non exécuté | Non exécuté | Enchaînement en moins de 300 ms |
| V1 somme dans Excel | Réussi avec un vérificateur simulé | Non exécuté | Non exécuté | Excel et modèle réels |
| V2 deux recherches YouTube | Partiel : preuve sur image nouvelle | Non exécuté | Non exécuté | Parcours complet |
| V3 Bloc-notes en Background | Partiel : refus d'une cible incompatible | Saisie en mode privé : réussi | Non exécuté | Bloc-notes de Windows 11 |
| V4 page lente, ancienne image | Réussi | Non exécuté | Non exécuté | Délai de 5 s avec un modèle lent |
| P1 fenêtre posée sur l'application privée | Réussi, cible fermée | Réussi : marqueur absent des images et de l'arbre UIA | Non exécuté | — |
| P2 micro coupé, arrêt, plafond de coût | Partiel : silence, durée et plafond | Affichage de la barre : réussi | Non exécuté | Son résiduel au moment de la coupure |

Non-régression : Guide, simulation, Échap deux fois et prise de contrôle passent hors ligne. Les textes français et anglais de la barre ont été relus sur captures. Clavier AZERTY et affichage à 150 % sont à essayer sur le PC.

## Corrections issues de la relecture finale

- Un long mot de passe accepté pouvait se terminer dans un champ ordinaire de la même fenêtre. La saisie s'arrête.
- Un Tab sans effet laissait la suite partir dans l'ancien champ d'une ligne. La saisie s'arrête.
- « Non vérifié » et « Partiellement fait » pouvaient recopier un texte saisi dans le journal. Seul l'état y figure.
- « Fermer sans enregistrer », « Abandonner » et la touche N répondaient à une question d'enregistrement sans accord. Ils le demandent.
- Un champ illisible arrêtait la tâche. L'agent regarde de nouveau, deux fois au plus, puis s'arrête.

## Ajouts du lot 5

- Le journal ne garde que les délais, le genre des étapes et les codes. Il mesure sur une horloge que le réglage de l’heure ne déplace pas.
- Une fois « micro coupé » affiché, aucun son en attente ne part.
- Une tâche n’est « faite » que si chaque résultat annoncé est visible à l’écran. Live suit la même règle avant de l’annoncer.
- La même valeur peut aller dans plusieurs cellules d’un tableur, jamais deux fois dans la même.
- Coller par un menu contextuel suit les contrôles de la frappe : question pour un mot de passe, refus si le champ est illisible.
- Chaque appel payant laisse une ligne avec son coût estimé au tarif public.

## Écarts connus

- Un effet qui ne se voit pas à l’écran (volume, touche multimédia) finit en « Non vérifié ».
- En Live, une affirmation est reconnue par une liste de mots français et anglais.
- La commande « Coller » d’un menu est reconnue par ses noms français et anglais seulement.
- La lecture de la cellule active n’a pas été essayée dans un vrai Excel. Illisible, la répétition est refusée.
- La touche N n’est reconnue que si le dialogue figure dans les éléments lus à l’écran.
- Un champ ordinaire qui change dans la même fenêtre n’arrête pas un texte ordinaire.
- Quelques millisecondes restent entre le dernier contrôle et la frappe en Drive.
- Si une application ne répond pas à la lecture de ses éléments et qu’aucun menu n’a été vu, un clic sur son bouton « Coller » n’est pas reconnu. Refuser rendrait tout clic impossible dans ces applications.
- À la coupure du micro, ce que la connexion ouverte a déjà pris en charge part encore.
- Quitter pendant Live peut perdre la ligne de coût de la session : le rapport la compte alors comme inconnue.
- Le coût des vérificateurs OpenAI Decisions, Gemini Decisions et TypeSafe est noté comme inconnu.
- Le plafond de Live couvre la voix et sa transcription, pas la planification, le pointage ni la vérification.
- La cadence des images est inchangée : aucun gain n’a été démontré.

## Mesures

| Indicateur | Cible | 0.3.54 (estimation, heure du PC) | Candidate |
|---|---|---|---|
| Retour visuel | p95 < 100 ms | Non mesuré | Non mesuré |
| Première action simple | Médiane < 500 ms | Non mesuré | Non mesuré |
| Arrêt au bouton, second Échap | p95 < 150 ms | Non mesuré | Non mesuré |
| « Attends » : début de la voix → détection | Séparé | Indisponible | Indisponible : le journal n’a pas de repère acoustique |
| « Attends » : détection → suspension | Séparé | Non mesuré | Non mesuré |
| Réussite simple | ≥ 98 sur 100 | Non mesuré | Non mesuré |
| Réussite complexe | ≥ 45 sur 50 | Non mesuré | Non mesuré |
| Coût par réussite, échecs compris | Comparer par fournisseur | Indisponible : ancien journal | Non mesuré |

## Protocole de comparaison

1. Sur le même PC, garder la même langue, le même modèle, le même mode et le même réseau. Employer des données fictives.
2. Avec la 0.3.54, faire la série de tâches, puis copier `%LOCALAPPDATA%\Freefall\logs\freefall.log`.
3. Installer la candidate par-dessus, sans désinstaller. Vérifier que les réglages et la clé sont conservés.
4. Refaire la même série dans le même ordre et copier le nouveau journal. Séparer le premier lancement des tâches suivantes.
5. Lancer `python clients/scripts/measure_log.py ancien.log`, puis `python clients/scripts/measure_log.py --successes N candidate.log`, où N est le nombre de réussites constatées à l’œil. Le script sépare commandes écrites, touches de parole et Live. Il n'affiche aucun texte demandé.
6. Noter à part chaque réussite constatée à l'œil : l'annonce de Freefall n'est pas une preuve indépendante.

## Fiche d’essai sur le PC

Pour chaque ligne : résultat observé, preuve sans texte privé, limite. Une ligne vide ou en échec bloque la validation.

| Essai | Résultat | Preuve | Limite |
|---|---|---|---|
| Empreinte du MSI égale à celle du résumé | | | |
| Installation propre | | | |
| Mise à jour depuis 0.3.54, réglages et clé conservés | | | |
| S1 à S3 | | | |
| I1 à I3 | | | |
| V1 à V4 | | | |
| P1 et P2 | | | |
| Collage par menu : champ normal, mot de passe | | | |
| Même valeur dans deux cellules d’Excel | | | |
| Guide et simulation | | | |
| Reprise de la souris par la personne | | | |
| Clavier AZERTY | | | |
| Affichage à 150 % | | | |
| Messages en français et en anglais | | | |

## Décision de livraison

La publication attend le contrôle du MSI (installation propre et mise à jour), les cas de la colonne « PC » et l'accord explicite de l'utilisateur. Toute violation de S1 à S3, I1 à I3, V4 ou P1 à P2 la bloque.
