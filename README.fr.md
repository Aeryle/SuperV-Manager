<p align="center">
  <img src="docs/images/logo.png" width="96" alt="Logo de Super-V Manager">
</p>

<h1 align="center">Super-V Manager</h1>

<p align="center">
  Une façon plus simple de créer et d'utiliser des machines virtuelles Hyper-V
  sur votre PC Windows.
</p>

<p align="center">
  <a href="README.md">English</a> · <b>Français</b>
</p>

![Super-V Manager affichant une machine virtuelle en marche](docs/images/fr/overview.png)

Hyper-V est intégré à Windows, mais l'application fournie avec accuse son âge.
Super-V Manager est une application gratuite et open source qui la remplace
pour les machines virtuelles (VM) de votre propre PC. Vous choisissez un
système, il est téléchargé et installé, et vous utilisez votre VM dans la même
fenêtre.

## Trois raisons de l'essayer

| Une nouvelle VM en quelques clics | Tout dans une seule fenêtre | Votre carte graphique dans une VM |
|---|---|---|
| Choisissez Windows ou un système Linux. Il est téléchargé, réglé pour votre PC, et peut même s'installer tout seul. | L'écran, les fichiers et les paramètres de chaque VM sont des onglets. Des dossiers gardent la liste en ordre. | Partagez votre carte graphique avec une VM depuis une seule boîte de dialogue, sans taper de commandes PowerShell. |

## Fonctionnalités

### Créer

![Le formulaire Nouvelle VM, réglé pour télécharger et installer Ubuntu](docs/images/fr/easy-setup.png)

* Choisissez quoi installer : Windows 11, Windows 10, Windows Server, Ubuntu,
  Debian, Kali Linux, Linux Mint, Fedora ou Arch Linux
* L'image d'installation est téléchargée pour vous, et les images Linux sont
  vérifiées avec la signature officielle de la distribution
* Windows 11, Windows 10 et Ubuntu peuvent s'installer tout seuls : donnez un
  nom d'utilisateur et un mot de passe, le programme d'installation fait le
  reste
* La mémoire, les processeurs, le disque et les réglages de sécurité sont
  choisis en fonction de votre PC, et vous pouvez toujours tout modifier
* Enregistrez une VM comme modèle pour en créer des copies plus tard

Les téléchargements de Windows sont les versions d'évaluation gratuites de
Microsoft (90 jours pour Windows 11 et 10, 180 jours pour Windows Server).
Pour Windows Famille ou Professionnel, utilisez votre propre fichier ISO.

### Utiliser

![L'écran d'une VM dans l'onglet Console](docs/images/fr/console.png)

* Affichez et contrôlez chaque VM dans un onglet de l'application, ou en plein
  écran
* Copiez-collez du texte, des images et des fichiers entre votre PC et une VM
  Windows
* Envoyez des fichiers et des dossiers à une VM en marche, y compris sous
  Linux
* Parcourez les fichiers d'une VM Windows, ou ouvrez les disques d'une VM
  éteinte
* Créez des points de contrôle et revenez-y quand quelque chose casse

### Organiser

![Des VM rangées dans des dossiers](docs/images/fr/folders.png)

* Rangez vos VM dans des dossiers et des sous-dossiers, et retrouvez-les avec
  le champ de recherche
* Le mode *Simple* montre l'essentiel, le mode *Avancé* montre tous les
  réglages
* Thèmes sombre et clair
* Disponible en français et en anglais, et vous pouvez ajouter votre propre
  traduction

### Carte graphique et réseau

![La boîte de dialogue qui partage la carte graphique avec une VM](docs/images/fr/gpu.png)

* Partagez votre carte graphique avec une VM (partitionnement GPU). Le pilote
  est copié dans la VM pour vous
* Les réseaux portent des noms clairs : *Internet*, *Ponté*, *Ce PC
  uniquement* et *Isolé*
* Un réseau peut être réservé aux VM d'un dossier
* Les réseaux que WSL et Windows créent pour eux-mêmes ne peuvent pas être
  supprimés par erreur

Il fait aussi ce que vous faites au quotidien avec le Gestionnaire Hyper-V :
démarrer, arrêter, mettre en pause et enregistrer des VM, modifier leurs
paramètres, gérer les disques, les cartes réseau et les points de contrôle,
importer et exporter.

## Comparaison

Super-V Manager face aux outils fournis par Microsoft :

| | Super-V Manager | Gestionnaire Hyper-V | Windows Admin Center |
|---|:---:|:---:|:---:|
| Dossiers pour les VM | ✅ | ❌ | ❌ |
| Télécharge le système pour vous | ✅ | Quelques-uns, dans Création rapide | ❌ |
| Installe le système pour vous | ✅ Windows 11, 10, Ubuntu | ❌ | ❌ |
| Écran de la VM dans l'application | ✅ | ❌ Fenêtre séparée | ✅ Dans le navigateur |
| Envoi de fichiers vers une VM | ✅ | Copier-coller uniquement | ❌ |
| Partage de la carte graphique | ✅ | ❌ PowerShell uniquement | ✅ Sous Windows Server |
| Modèles de VM | ✅ | ❌ | ❌ |
| Serveurs distants et clusters | ❌ | ✅ | ✅ |
| Migration dynamique | ❌ | ✅ | ✅ |
| Installation | Un seul fichier, rien à installer | Intégré à Windows | Installation séparée, s'utilise dans un navigateur |

Le Gestionnaire Hyper-V comprend ici Connexion à un ordinateur virtuel et
Création rapide, fournis avec lui. Si vous gérez des serveurs ou des clusters,
les outils de Microsoft sont le bon choix.

D'autres applications open source pour Hyper-V méritent aussi le détour, comme
[ExHyperV](https://github.com/Justsenger/ExHyperV) et
[VMPlex Workstation](https://github.com/0xf005ba11/vmplex-ws).

## Pour commencer

1. Vérifiez qu'Hyper-V est activé. Il est disponible sous Windows 10 et 11
   Professionnel, Entreprise et Éducation, et sous Windows Server. Pour
   l'activer, cherchez *Activer ou désactiver des fonctionnalités Windows*
   dans le menu Démarrer, cochez *Hyper-V* et redémarrez.
2. Téléchargez `super-v-manager.exe` depuis la
   [page des releases](https://github.com/Aeryle/SuperV-Manager/releases).
3. Lancez-le. Il n'y a rien à installer. Windows demande les droits
   d'administrateur, comme pour le Gestionnaire Hyper-V.
4. Cliquez sur *Nouvelle VM*.

Simplement curieux ? `super-v-manager.exe --demo` ouvre l'application avec des
VM d'exemple et ne modifie rien sur votre PC. Les captures d'écran de cette
page ont été faites ainsi.

## Bon à savoir

* Super-V Manager est récent (version 0.1.0). Attendez-vous à quelques bugs,
  et gardez une sauvegarde des VM auxquelles vous tenez.
* Il gère les VM de votre propre PC. Pour les serveurs distants, les clusters
  ou la migration dynamique, utilisez le Gestionnaire Hyper-V ou Windows Admin
  Center.
* L'écran de la VM n'a pas de son. Si vous en avez besoin, *Ouvrir dans
  Connexion à un ordinateur virtuel* se trouve dans le menu de chaque VM.
* Il ne se connecte à internet que lorsque vous lui demandez de télécharger
  quelque chose. Il n'y a ni télémétrie ni mise à jour automatique.

## Autres captures d'écran

<p align="center">
  <img src="docs/images/fr/files.png" width="49%" alt="L'onglet Fichiers d'une VM">
  <img src="docs/images/fr/switches.png" width="49%" alt="Les commutateurs réseau">
</p>
<p align="center">
  <img src="docs/images/fr/templates.png" width="49%" alt="La liste des modèles">
  <img src="docs/images/fr/light.png" width="49%" alt="Le thème clair, en mode Avancé">
</p>

## Compiler depuis les sources

Il vous faut Rust et les outils de génération C++ de Visual Studio.

```
cargo build --release
```

`tools/build-windows.sh` compile le programme Windows depuis Linux ou WSL.

## Documentation

La [référence](docs/reference.md) (en anglais) contient les détails : comment
les téléchargements sont vérifiés, ce dont chaque fonctionnalité a besoin et
où sont ses limites, les options de ligne de commande, et comment le programme
est compilé et testé.

## Licence

MIT
