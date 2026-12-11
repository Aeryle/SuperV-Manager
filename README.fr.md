# Super-V Manager

[English](README.md) · **Français**

Une application Windows native pour gérer les machines virtuelles Hyper-V de
votre propre PC. Elle couvre le travail de tous les jours du Gestionnaire
Hyper-V et ajoute ce qui y manque : des dossiers, une création qui télécharge
et vérifie l'image d'installation pour vous, une console dans un onglet, le
transfert de fichiers et l'accélération GPU en une seule fenêtre.

![La vue d'ensemble d'une machine virtuelle en cours d'exécution, avec l'arborescence des dossiers à gauche](docs/images/fr/overview.png)

*Les images de cette page montrent le mode démonstration (`--demo`) : un hôte
simulé qui permet d'essayer toute l'interface sans Hyper-V.*

## Ce qu'elle apporte de plus que le Gestionnaire Hyper-V

Par rapport aux outils fournis avec Windows : le Gestionnaire Hyper-V,
Connexion à un ordinateur virtuel et Création rapide.

| | Avec les outils de Windows | Avec Super-V Manager |
|---|---|---|
| **Retrouver ses machines virtuelles** | Une seule liste à plat | Des dossiers, imbriqués à volonté, et un champ de recherche |
| **En créer une** | Un assistant qui demande génération, mémoire, commutateur et disque, page après page | Dites ce que vous voulez installer ; la machine virtuelle est dimensionnée pour votre PC |
| **Images d'installation** | Vous trouvez, téléchargez et vérifiez l'image vous-même ; Création rapide propose une courte galerie | Six distributions Linux, téléchargées puis vérifiées avec la signature du projet ; les évaluations de Windows 11, 10 et Server depuis les serveurs de Microsoft |
| **Installer le système** | Le programme d'installation pose ses questions | Windows 11, Windows 10 et Ubuntu s'installent sans leurs questions, avec le compte que vous avez choisi |
| **Écran, clavier et souris** | Une fenêtre Connexion à un ordinateur virtuel séparée par machine | Un onglet *Console* qui se connecte tout seul |
| **Fichiers** | Copier-coller dans une session étendue, ou PowerShell | Un onglet *Fichiers* : envoyer des fichiers à un invité en marche, parcourir un invité Windows, ouvrir les disques d'une machine éteinte |
| **Carte graphique** | Aucune interface : le partitionnement de GPU se règle en PowerShell et les fichiers du pilote se copient à la main | Une seule fenêtre qui fait tout le travail, pilote compris |
| **Points de départ** | Exporter et importer | Des modèles : les réglages seuls, ou une copie complète avec tout ce qui est installé |
| **Commutateurs virtuels** | Externe, Interne, Privé | *Ponté*, *Ce PC uniquement*, *Isolé*, chacun avec une phrase qui dit ce qu'il fait ; un commutateur peut appartenir à un dossier |
| **Interface** | La console de gestion classique | *Simple* ou *Avancé*, sombre ou clair, en français ou en anglais, traduisible avec un seul fichier |

## De plus près

### Les dossiers

Mettez un `/` dans un nom et il devient un dossier : `Lab/Web/Frontend` se
trouve dans *Web*, lui-même dans *Lab*. Les dossiers s'ouvrent, se replient,
se renomment, s'imbriquent et acceptent qu'on y dépose une machine virtuelle.

La structure est enregistrée dans les noms eux-mêmes, dans Hyper-V. Il n'y a
pas de base de données annexe à perdre, et tous les autres outils voient les
mêmes noms. Les nouvelles machines virtuelles rangent leurs fichiers dans une
arborescence de répertoires correspondante.

![Un dossier contenant un sous-dossier et deux machines virtuelles](docs/images/fr/folders.png)

### Une création simple, avec des téléchargements vérifiés

*Nouvelle VM › Simple* demande ce qu'il faut installer et pose quelques
questions simples : le nom, *La machine virtuelle doit-elle avoir accès à
internet ?* et d'où vient l'image d'installation. La génération, le démarrage
sécurisé, le TPM, les processeurs, la mémoire et le disque sont choisis pour
votre PC.

![Le formulaire Simple, réglé pour télécharger Ubuntu Desktop et l'installer sans poser de questions](docs/images/fr/easy-setup.png)

- **La télécharger pour moi.** Ubuntu Desktop et Server, Debian, Kali Linux,
  Linux Mint, Fedora et Arch Linux sont téléchargés, puis vérifiés avec la
  signature OpenPGP de la distribution. Les clés de signature sont intégrées
  à l'application, et un fichier qui ne passe pas est supprimé. Les empreintes
  figurent dans la [référence](docs/reference.md) (en anglais).
- **Windows aussi.** Windows 11 et Windows 10 Entreprise (évaluation, 90
  jours) et Windows Server 2025, 2022, 2019, 2016 et 2012 R2 (évaluation, 180
  jours) viennent du Centre d'évaluation de Microsoft, dans la langue de votre
  choix. Microsoft ne publie aucune signature pour ces images, et
  l'application le dit au lieu de les déclarer vérifiées. Elle s'assure en
  revanche que chaque adresse du parcours est bien celle de Microsoft, que le
  fichier est complet et dans la langue demandée, et que c'est un disque
  d'installation de Windows. Elle affiche le SHA-256 à la fin.
- **Votre propre image.** Un fichier que vous choisissez est examiné, pas cru
  sur son nom : le formulaire dit ce qu'il a reconnu. Une image de Windows 11
  ou de Windows 10 venue de la page de téléchargement de Microsoft peut être
  comparée aux sommes de contrôle que Microsoft y publie (*La comparer aux
  sommes de contrôle de Microsoft*).
- **Installer sans poser de questions.** Pour Windows 11, Windows 10 et
  Ubuntu, donnez un nom d'utilisateur et un mot de passe : le programme
  d'installation trouve ses réponses sur un petit disque d'installation placé
  à côté de la machine virtuelle (celui d'Ubuntu demande une fois s'il faut
  continuer). La Vue d'ensemble propose ensuite de retirer ce disque.
- **Modifier…** passe le tout au formulaire *Personnalisé*, avec toutes les
  options.

### Une console dans un onglet

Chaque machine virtuelle a un onglet *Console* : son écran, son clavier et sa
souris dans l'application. Un double-clic sur une machine virtuelle l'ouvre,
et il se connecte tout seul dès que la machine fonctionne.

![L'onglet Console, connecté à l'invité de démonstration](docs/images/fr/console.png)

- **Le clavier est le vrai.** Ce sont les touches que vous pressez qui sont
  envoyées, pas des caractères : dispositions, AltGr, touches mortes et pavé
  numérique se comportent comme sur un vrai clavier. Verr. num et Verr. maj
  de la machine virtuelle suivent ceux de votre PC.
- **Les raccourcis vont là où on les attend.** Tant que la machine virtuelle a
  le clavier, la touche Windows, Alt+Tab et Impr. écran lui sont destinés. Un
  menu les envoie quand quelque chose les retient en chemin.
- **Un seul pointeur, sans capture.** La souris entre et sort librement.
- **Pensée pour être utilisée à distance.** Elle fonctionne de la même façon
  quand vous accédez à votre PC avec un logiciel de prise en main à distance
  comme Parsec ou le Bureau à distance.
- **Un presse-papiers partagé.** Dans la session étendue, texte, images et
  fichiers se copient entre votre PC et la machine virtuelle, et l'écran de
  l'invité prend la taille de la fenêtre. Sans elle, le texte du
  presse-papiers peut être tapé dans la machine virtuelle touche par touche,
  ce qui marche aussi à une invite de connexion ou dans un menu de démarrage.
- **Un chemin court entre la touche et l'image.** Dans la session de base,
  rien n'est compressé ni mis en file d'attente, et quand Hyper-V le propose
  l'image est lue directement dans une mémoire partagée.

| Touches | |
|---|---|
| `Ctrl+Alt+←` | rendre le clavier à votre PC |
| `Ctrl+Alt+Fin` | Ctrl+Alt+Suppr dans la machine virtuelle |
| `Ctrl+Alt+Entrée` | activer ou quitter le plein écran |

### Des fichiers vers l'invité, et retour

![L'onglet Fichiers : des fichiers en attente d'envoi, et les dossiers de l'invité](docs/images/fr/files.png)

- **Envoyer à l'invité** : copier des fichiers et des dossiers entiers dans un
  invité en marche, sans mot de passe. Cela fonctionne aussi avec les invités
  Linux.
- **Parcourir l'invité** : se connecter à un invité Windows en marche pour le
  parcourir, y envoyer des fichiers, en récupérer, en supprimer et créer des
  dossiers.
- **Accès hors ligne** : monter sur votre PC les disques d'une machine
  virtuelle éteinte, en lecture seule ou en lecture-écriture, et les ouvrir
  dans l'Explorateur de fichiers.
- **Outils de disque** : créer, inspecter, étendre, réduire, compacter,
  convertir et fusionner des fichiers VHD et VHDX.

### L'accélération GPU en une seule fenêtre

Hyper-V sait partager une part de votre carte graphique avec une machine
virtuelle (partitionnement de GPU), mais Windows n'offre aucune interface
pour cela. Ici, c'est une seule fenêtre, en mode *Avancé* :

![La fenêtre GPU : la carte graphique à partager, sa part, et ce que la configuration modifie](docs/images/fr/gpu.png)

- elle choisit par défaut la carte graphique dédiée et vous laisse régler sa
  part ;
- elle copie le pilote GPU de votre PC dans l'invité Windows, là où Windows le
  cherche ;
- elle ajuste les réglages dont une machine virtuelle avec GPU a besoin, et
  vous dit lesquels.

Après une mise à jour du pilote sur votre PC, *Mettre à jour les pilotes de
l'invité* remet l'invité au même niveau. *Désactiver* détache le GPU.

### Des commutateurs qui disent ce qu'ils font

![Le gestionnaire de commutateurs, avec un commutateur qui appartient au dossier Lab/Web](docs/images/fr/switches.png)

- Les trois types d'Hyper-V portent des noms clairs : *Ponté* (les machines
  virtuelles apparaissent sur votre réseau), *Ce PC uniquement* et *Isolé*.
  Le « Default Switch » de Windows est présenté comme *Internet*.
- **Commutateurs de dossier.** Un commutateur peut appartenir à un dossier.
  Il n'est alors proposé qu'aux machines virtuelles de ce dossier, ce qui
  garde le réseau d'un labo dans le labo. C'est un garde-fou de cette
  application, pas une barrière de sécurité : les autres outils n'en savent
  rien.
- **Rétablir les valeurs par défaut** ramène les commutateurs à trois
  commutateurs clairement nommés, après avoir montré exactement ce qui serait
  supprimé.
- **Les commutateurs des autres programmes sont laissés tranquilles.** Ceux
  que WSL et Windows créent pour eux-mêmes sont affichés avec leur
  propriétaire et ne peuvent être ni supprimés, ni renommés, ni restreints
  ici.

### Les modèles

Enregistrez une machine virtuelle comme point de départ, de deux façons :
ses réglages seuls, ou une copie complète avec tout ce qui est installé sur
ses disques. *Nouvelle VM › À partir d'un modèle* crée à partir de l'un comme
de l'autre ; le nom, les processeurs, la mémoire et le réseau restent
réglables.

![La liste des modèles : une copie complète et une configuration](docs/images/fr/templates.png)

### Simple ou avancé, sombre ou clair, dans votre langue

- Le sélecteur **Simple | Avancé** de la barre du haut décide de ce qui est
  affiché. *Simple* s'en tient à ce que la plupart des gens modifient ;
  *Avancé* montre tous les réglages.
- Des thèmes **sombre et clair**.
- **Le français et l'anglais** sont intégrés, et l'interface suit la langue de
  Windows. Une traduction tient dans un fichier JSON : *Ajouter ou modifier
  une traduction…* vous donne un modèle avec tous les textes, et *Recharger
  les traductions* applique vos changements sans redémarrer.

![La même vue d'ensemble avec le thème clair, en mode Avancé](docs/images/fr/light.png)

### Et le travail de tous les jours

- Démarrer, arrêter, éteindre, enregistrer, mettre en pause, reprendre et
  réinitialiser
- Une vue d'ensemble en direct : aperçu de l'écran, historique du processeur,
  mémoire demandée à côté de la mémoire attribuée, durée d'activité et
  adresses IP de l'invité
- Paramètres : processeurs, virtualisation imbriquée, mémoire statique ou
  dynamique, démarrage sécurisé, TPM, ordre de démarrage, actions
  automatiques de démarrage et d'arrêt, services d'intégration, notes
- Stockage : disques, lecteurs de DVD, images ISO et contrôleurs SCSI
- Réseau : cartes, commutateur, VLAN, adresse MAC
- Les points de contrôle sous forme d'arbre : créer, appliquer, renommer,
  exporter, supprimer un point ou toute une branche
- Importer, exporter, renommer, supprimer ; paramètres de l'hôte Hyper-V
- Une liste *Activité* qui montre ce qui est en cours, avec la progression et
  *Annuler*

## Ce qu'elle ne fait pas

- Elle gère le PC sur lequel elle tourne. Les autres ordinateurs, les
  clusters, le réplica et la migration dynamique restent l'affaire du
  Gestionnaire Hyper-V.
- La session étendue intégrée transporte le presse-papiers et la taille de
  l'écran, pas le son ni les lecteurs. *Ouvrir dans Connexion à un ordinateur
  virtuel* reste dans le menu de chaque machine virtuelle pour cela.
- L'installation sans questions couvre Windows 11, Windows 10 et Ubuntu. Les
  autres systèmes posent leurs questions dans la console.
- Les éditions Famille et Professionnel de Windows ne sont pas téléchargées :
  Microsoft ne les distribue que par sa page de téléchargement. Le formulaire
  en donne l'adresse et prend le fichier.
- La copie du pilote GPU dans un invité fonctionne pour les invités Windows
  dont le disque système n'est pas chiffré avec BitLocker, machine virtuelle
  éteinte.

C'est la version 0.1.0 : un logiciel jeune. Exportez les machines virtuelles
qui comptent pour vous, ou créez-en un point de contrôle, avant de les confier
à un nouvel outil, quel qu'il soit.

## Pour commencer

Il vous faut :

- un PC 64 bits sous Windows 10 ou Windows 11 (Professionnel, Entreprise ou
  Éducation) ou Windows Server, avec Hyper-V activé, module PowerShell
  compris ;
- un compte autorisé à gérer Hyper-V : un administrateur, ou un membre du
  groupe local *Administrateurs Hyper-V*.

Il n'y a pas de programme d'installation. Le logiciel est un seul fichier,
`super-v-manager.exe`, sans rien d'autre à installer. Il demande l'élévation
quand votre compte peut l'accorder, comme le fait le Gestionnaire Hyper-V.

```
super-v-manager.exe                 gérer Hyper-V sur cet ordinateur
super-v-manager.exe --demo          essayer l'interface avec un hôte simulé
super-v-manager.exe --light         démarrer avec le thème clair
super-v-manager.exe --language fr   utiliser cette langue pour cette fois
```

Les préférences, les modèles et les langues ajoutées sont conservés dans
`%APPDATA%\Super-V Manager`.

## Ce qu'elle fait de votre PC et de votre réseau

- Elle n'utilise internet que pour ce que vous lui demandez : télécharger une
  image d'installation, ou récupérer les sommes de contrôle publiées par
  Microsoft pour y comparer un fichier. Dans les deux cas en `https`
  uniquement.
- Le mot de passe d'une installation sans questions ne passe jamais par
  PowerShell et est effacé de la liste d'activité. Sur le disque
  d'installation d'Ubuntu, il est stocké sous forme d'empreinte salée ;
  Windows en a besoin en clair, et c'est pourquoi la Vue d'ensemble vous
  rappelle de retirer le disque.
- Les dossiers vivent dans les noms de vos machines virtuelles, et le dossier
  d'un commutateur dans les notes de ce commutateur. C'est Hyper-V lui-même
  qui les conserve, et les autres outils les voient donc aussi ; l'application
  ne retient que les dossiers encore vides.

## Compilation

Sous Windows, avec Rust et les outils de génération C++ de Visual Studio :

```
cargo build --release
```

Depuis WSL ou Linux, en s'appuyant sur une installation existante de Visual
Studio et du SDK Windows :

```
tools/build-windows.sh
```

Le résultat est `target/x86_64-pc-windows-msvc/release/super-v-manager.exe`.
`cargo test` lance les tests, qui n'ont besoin ni d'Hyper-V ni du réseau.

## Pour aller plus loin

La [référence](docs/reference.md) (en anglais) contient le reste : les clés de
signature et ce qui est vérifié exactement dans un téléchargement, tout sur la
console et la session étendue, les limites de chaque fonction, l'autotest pour
un hôte réel, ce que couvrent les tests et la façon dont le programme est
construit.

## Licence

MIT.
