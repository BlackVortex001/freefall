# Freefall Windows 0.4 — Lot 5, finalisation et décision de livraison

**Proposition du 24 décembre 2026** · Branche `windows-app-930` · Base auditée `365903d` (MSI 0.3.65) · Référence de comparaison 0.3.54

Ce lot complète la [spécification 0.4](2026-12-24-freefall-windows-design.md). Le [rapport de recette](2026-12-24-freefall-windows-recette-0.4.md) distingue les doubles de test, Windows Server en CI et le PC Windows 11. Les douze cas sur PC restent à exécuter. Le numéro du MSI identifie une construction, sans préjuger de sa validation.

**Résultat attendu** — Une seule candidate sur le fork, reliée aux tests du même commit, et un rapport permettant de décider si elle peut être publiée. Les identifiants FF ci-dessous sont locaux au document.

## FF-01 — Faire dépendre toute annonce de réussite des effets observés

**P0 · Aucune dépendance · V1 à V4, I2**

Aujourd’hui, une consigne encadre la voix Live et le planificateur peut conclure sur un jugement global quand les effets attendus manquent. Appliquer le même verdict aux actions Live directes et aux tâches déléguées, dans la barre, le texte et la voix.

- Avant l’action, identifier chaque effet demandé. Après la dernière action pertinente, vérifier la bonne cible et la bonne tâche par UIA ou image récente autorisée. Un appel accepté, une image antérieure et un résultat du modèle seul ne prouvent rien.
- Réserver « Terminé » à tous les effets confirmés. Si une partie seule est prouvée, nommer ce qui manque. Sans critères exploitables, preuve ou réponse sous cinq secondes, afficher « Non vérifié ». Préserver « Bloqué » et « Arrêté » face aux réponses tardives.
- Empêcher la diffusion d’une conclusion libre tant que le verdict manque. Si l’audio précède la transcription et ne peut pas être contrôlé, couper la restitution de cette réponse dès son début et afficher le verdict local. Une correction après lecture arrive trop tard.

**Recette** — Sur les deux chemins, provoquer une somme de 60 sans formule, une preuve complète, une ancienne image, un vérificateur absent et un arrêt en attente. Injecter une annonce prématurée, audio avant texte inclus. Vérifier ce qui atteint réellement le haut-parleur et l’écran. Seule la preuve complète autorise le succès.

## FF-02 — Rendre les journaux partageables par défaut

**P0 · Aucune dépendance · P1, S2**

Limiter les événements persistés à des champs autorisés tels que l’identifiant local de tâche, le type d’action, le mode, la durée, le volume, le verdict et un code d’erreur. Exclure demandes, transcriptions, réponses libres, valeurs saisies ou collées, URL complètes, titres, contenu UIA, médias et secrets, y compris dans les exceptions. Appliquer la règle avant écriture côté client et moteur. « Copier le journal » doit aussi exclure les anciennes lignes non filtrées après mise à jour.

**Recette** — Placer des marqueurs fictifs distincts dans une demande, une réponse Live, un champ, une clé et une erreur fournisseur. Provoquer succès, refus, résultat partiel et panne. Aucun marqueur dans les nouveaux fichiers ni dans la copie, même avec un ancien journal présent. Les durées et motifs restent exploitables.

## FF-03 — Garantir la coupure du micro jusque dans la file d’envoi

**P0 · Aucune dépendance · P2, I3**

À la coupure, invalider la capture courante, écarter ses blocs en attente et vérifier leur validité au dernier envoi vers le fournisseur. Confirmer « Micro coupé · Écran partagé » une fois cette barrière effective. Les données déjà transmises ne peuvent pas être rappelées. La seconde de zéros produite par `mute_clicked` pour terminer la phrase est du silence synthétique. Elle peut partir uniquement dans la session encore coupée. Stop et plafond ferment les deux flux et annulent les envois en attente, silence compris.

**Recette** — Bloquer le transport, remplir la file avec des blocs identifiables, couper puis débloquer. Zéro bloc micro sortant après coupure effective. Réactiver puis arrêter et relancer sans délai. Aucun son ni silence de l’ancienne capture ne traverse la transition. Vérifier séparément le plafond et le maintien de l’écran pendant la seule coupure micro.

## FF-04 — Autoriser la même valeur dans deux cellules distinctes

**P0 · Dépend de FF-01 · V1, V4**

Après un résultat contredit, `refuses_retyping` peut refuser la même chaîne partout dans la tâche. Autoriser une nouvelle saisie demandée si une observation fraîche distingue sans ambiguïté le classeur, la feuille et la cellule de destination. Une flèche envoyée ou une coordonnée de souris ne suffit pas. Si la destination est inconnue ou l’effet précédent incertain sur la même cible, suspendre sans retaper. Conserver les protections hors Excel.

**Recette** — Demander 10 en A1 et A2, contredire la première conclusion puis vérifier les deux cellules et la formule donnant 20. Simuler une flèche sans effet, une sélection illisible et un retour en A1 déjà remplie. Aucune duplication ni écrasement.

## FF-05 — Protéger le collage par menu contextuel

**P0 · Aucune dépendance · S1 à S3**

Traiter « Coller » et « Paste » comme une saisie, quel que soit le chemin utilisé par l’agent (menu, raccourci ou action d’accessibilité). Identifier le champ destinataire derrière le menu et le revérifier après tout accord. Champ confidentiel, accord spécifique sans révéler le contenu. Champ ou commande indéterminé, suspendre et proposer le geste manuel. Un changement de cible annule l’accord. Ne pas lire le presse-papiers pour instruire la décision.

**Recette** — Essayer en français et en anglais sur champ ordinaire, mot de passe, UIA indisponible et changement de fenêtre pendant la question. Vérifier le collage autorisé une fois et zéro insertion dans chaque cas refusé ou incertain, y compris par clic sur le menu.

## FF-06 — Mesurer la latence et le coût complet

**P1 · Dépend de FF-01, FF-02 et FF-03**

Étendre `clients/scripts/measure_log.py` en préservant la lecture des anciens journaux. Calculer les durées sur une horloge monotone commune ou à partir de durées locales, sans soustraire les horloges de deux processus. Distinguer les estimations historiques sur horloge civile des mesures directes.

- Mesurer entrée locale → état affiché, validation ou fin de parole → première action utile, Stop ou second Échap → blocage des injections, âge de l’image et durée de tâche. Pour « attends », séparer début acoustique → détection et détection → suspension. Sans repère acoustique externe, marquer la première durée indisponible.
- Ventiler par fournisseur le coût Live, transcription, planification et vérification avec image, sans double compte. Distinguer estimation et facture. Signaler les postes inconnus et le périmètre du plafond Live. Diviser la dépense totale, échecs compris, par les réussites constatées indépendamment. Sans réussite ou coût complet, laisser le ratio indisponible.

**Recette** — Tester un saut d’horloge civile, deux tâches entrelacées, une mesure manquante, un échec facturé et zéro réussite. Vérifier médiane, p95, effectif et échecs sur une série connue. Aucun texte utilisateur dans le rapport.

## FF-07 — Tester et construire le même commit sur Windows

**Bloquant · Dépend de FF-01 à FF-06 pour la candidate**

Dans `.github/workflows/windows-app-build.yml`, `[shots]` déclenche actuellement les tests de bout en bout et exclut le MSI. Faire exécuter ces tests aussi pour `[build]` et le lancement manuel, puis conditionner le MSI à leur réussite sur le même SHA. Garder `[shots]` seul sans MSI. Conserver les contrôles du paquet et les tests partagés des clients concernés.

**Recette** — Une suite vide, ignorée ou en échec bloque le paquet. Sur succès, consigner le SHA complet, le lien du run, les résultats, la version et le SHA-256 de l’unique MSI contrôlé. Aucun déclenchement de publication.

## FF-08 — Décider sur le PC Windows 11

**Bloquant · Dépend de FF-07**

1. Vérifier l’empreinte du MSI. Tester une installation propre puis, sur un profil restauré, la mise à jour depuis 0.3.54. Contrôler la conservation des réglages et de l’accès au fournisseur sans exposer la clé.
2. Exécuter les [douze scénarios détaillés, section 4](2026-12-24-freefall-windows-design.md#4-recette-windows-04) avec données fictives, destinations sensibles simulées, micro, modèle et applications réels. Reporter pour chaque cas le résultat observé, la preuve indépendante expurgée et toute limite dans la colonne PC du rapport.

| Cas | Points à constater sur PC |
|---|---|
| S1, S2, S3 | Pannes UIA, Tab lent et changement de cible, collage contextuel, accord distinct par effet sensible |
| I1, I2, I3 | « Attends » en pleine saisie, arrêt et réponse tardive, Ctrl+Espace puis Live en moins de 300 ms et relance immédiate |
| V1, V2, V3, V4 | Excel avec formule et valeurs répétées, deux recherches YouTube dans le même onglet, Bloc-notes en Background, page lente et image périmée |
| P1, P2 | Fenêtre privée occultée puis fermée, coupure micro avec file pleine, arrêt et plafond séparés |

3. Vérifier aussi Guide, simulation, intervention physique, AZERTY, affichage à 150 % et messages français et anglais. En Background, un refus explicite d’une cible incompatible est acceptable. Un succès sans preuve bloque la livraison.
4. Comparer 0.3.54 et la candidate sur le même PC, à applications, modèle, réseau, langue et ordre des tâches identiques. Séparer démarrage à froid et session active, texte, Ctrl+Espace et Live. Publier les mesures FF-06 et les écarts. Signaler les valeurs non comparables.

**Objectifs à calibrer** — Retour visuel p95 < 100 ms, première action simple médiane < 500 ms en session active, arrêt local p95 < 150 ms, au moins 98 réussites simples sur 100 et 45 complexes sur 50. Un échantillon incomplet ne démontre pas ces objectifs. Garder la cadence visuelle actuelle sans gain mesuré à coût comparable.

**Décision** — Toute violation P0, tout cas PC manquant ou échoué, une installation défaillante ou un MSI sans preuve CI du même SHA bloque la validation. Documenter les écarts P1 sans en faire des seuils automatiques de rejet. Même après validation, chaque publication sur le fork exige l’accord explicite de l’utilisateur.

**Report en 0.5** — La reprise explicite reste admise en 0.4. La correction conversationnelle continue, la refonte de la barre, le guidage multi-écrans et le mode professeur relèvent de la 0.5.
