# Freefall Windows 0.4 — Rapport de recette

État au 24 décembre 2026, branche `windows-app-930`. Spécification : [2026-12-24-freefall-windows-design.md](2026-12-24-freefall-windows-design.md).

**La candidate n'est pas encore validée.** Les protections passent leurs tests automatiques. Aucun essai avec un vrai modèle, une vraie voix et de vraies applications n'a été fait sur cette version. Aucune mesure de vitesse ou de réussite n'existe donc pour elle.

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

## Écarts connus

- Les résultats attendus sont demandés au modèle par consigne. S'il n'en écrit pas, un seul jugement global décide de la fin.
- En Live, une affirmation orale n'est encadrée que par la consigne. Seuls les états des tâches suivent la preuve.
- La touche N n'est reconnue que si le dialogue figure dans les éléments lus à l'écran.
- Un champ ordinaire qui change dans la même fenêtre n'arrête pas un texte ordinaire : une cellule ou une barre d'adresse change d'identité pendant la frappe.
- Quelques millisecondes restent entre le dernier contrôle et la frappe en Drive.
- Coller par le menu contextuel n'est pas contrôlé comme champ mot de passe.
- La vérification ajoute un appel avec image par tâche, non compté dans le coût affiché de Live.
- La cadence des images est inchangée : aucun gain n'a été démontré, la spécification demande alors de la conserver.

## Mesures

| Indicateur | Cible | Candidate |
|---|---|---|
| Retour visuel | p95 < 100 ms | Non mesuré |
| Première action simple | Médiane < 500 ms | Non mesuré |
| Arrêt local | p95 < 150 ms | Non mesuré |
| Interruption vocale | Détection et arrêt séparés | Non mesuré ; le journal ne donne pas le début acoustique |
| Réussite simple | ≥ 98 sur 100 | Non mesuré |
| Réussite complexe | ≥ 45 sur 50 | Non mesuré |
| Coût par tâche réussie | Comparer par fournisseur | À calculer à la main avec la facture du fournisseur |

## Protocole de comparaison

1. Sur le même PC, garder la même langue, le même modèle, le même mode et le même réseau. Employer des données fictives.
2. Avec la 0.3.54, faire la série de tâches, puis copier `%LOCALAPPDATA%\Freefall\logs\freefall.log`.
3. Installer la candidate par-dessus, sans désinstaller. Vérifier que les réglages et la clé sont conservés.
4. Refaire la même série dans le même ordre et copier le nouveau journal.
5. Lancer `python clients/scripts/measure_log.py ancien.log candidate.log`. Le script sépare commandes écrites, touches de parole et Live. Il n'affiche aucun texte demandé.
6. Noter à part chaque réussite constatée à l'œil : l'annonce de Freefall n'est pas une preuve indépendante.

## Décision de livraison

La publication attend le contrôle du MSI (installation propre et mise à jour), les cas de la colonne « PC » et l'accord explicite de l'utilisateur. Toute violation de S1 à S3, I1 à I3, V4 ou P1 à P2 la bloque.
