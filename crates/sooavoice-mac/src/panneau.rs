//! Petite fenêtre toujours visible qui ne prend JAMAIS le clavier : NSPanel « non activant ». Fil principal.
//! Toutes les places sont en points, depuis le coin haut gauche de l'écran principal.

use crate::regles::Cadre;
use objc2::rc::{Allocated, Retained};
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send};
use objc2_app_kit::{
    NSBackingStoreType, NSBezierPath, NSColor, NSCompositingOperation, NSEvent, NSEventModifierFlags, NSImage, NSPanel, NSScreen, NSStatusWindowLevel, NSView,
    NSWindowAnimationBehavior, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_core_foundation::CFData;
use objc2_core_graphics::{
    CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGDataProvider, CGImage, CGImageAlphaInfo, CGImageByteOrderInfo,
};
use objc2_foundation::{NSPoint, NSRect, NSSize};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

pub type Couleur = (u8, u8, u8);

pub fn couleur((r, v, b): Couleur) -> Retained<NSColor> {
    let f = |c: u8| f64::from(c) / 255.0;
    NSColor::colorWithSRGBRed_green_blue_alpha(f(r), f(v), f(b), 1.0)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Souris {
    /// Bouton gauche enfoncé, à cette place dans le panneau.
    Appui { x: f64, y: f64 },
    /// Déplacement, bouton gauche tenu ; [`souris`] donne la place à l'écran.
    Glisse,
    Relache,
    /// Clic droit, ou Ctrl+clic. Place à l'écran.
    Menu { x: f64, y: f64 },
}

enum Dessin {
    Rien,
    Image(Retained<NSImage>),
    Bulle { fond: Couleur, filet: Couleur },
}

struct Etat {
    dessin: RefCell<Dessin>,
    gerer: Rc<dyn Fn(Souris)>,
    /// Un appui gauche est en cours : pas après un Ctrl+clic, dont le relâchement est ignoré.
    appui: Cell<bool>,
}

define_class!(
    // SAFETY : NSPanel peut être dérivé ; aucune règle de cycle de vie changée ; pas de Drop.
    #[unsafe(super(NSPanel))]
    #[thread_kind = MainThreadOnly]
    #[name = "SooavoicePanneau"]
    struct Fenetre;

    impl Fenetre {
        #[unsafe(method(canBecomeKeyWindow))]
        fn peut_prendre_le_clavier(&self) -> bool {
            false
        }

        #[unsafe(method(canBecomeMainWindow))]
        fn peut_devenir_principale(&self) -> bool {
            false
        }
    }
);

define_class!(
    // SAFETY : NSView peut être dérivée ; pas de Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "SooavoiceVue"]
    #[ivars = Etat]
    struct Vue;

    impl Vue {
        /// Y vers le bas, comme partout dans Sooavoice.
        #[unsafe(method(isFlipped))]
        fn est_retournee(&self) -> bool {
            true
        }

        /// Le premier clic agit, même si une autre application est active.
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepte_le_premier_clic(&self, _: Option<&NSEvent>) -> bool {
            true
        }

        /// Les textes posés dessus ne prennent pas les clics. `p` est dans le repère de la vue parente.
        #[unsafe(method(hitTest:))]
        fn cible_du_clic(&self, p: NSPoint) -> *const NSView {
            let c = self.frame();
            let dedans = Cadre { x: c.origin.x, y: c.origin.y, l: c.size.width, h: c.size.height }.contient(p.x, p.y);
            if dedans { &**self } else { std::ptr::null() }
        }

        #[unsafe(method(drawRect:))]
        fn dessiner(&self, _: NSRect) {
            let cadre = self.bounds();
            match &*self.ivars().dessin.borrow() {
                Dessin::Rien => {}
                // SAFETY : pas d'options. `true` : tient compte du repère retourné de cette vue.
                Dessin::Image(i) => unsafe {
                    let entiere = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(0.0, 0.0));
                    i.drawInRect_fromRect_operation_fraction_respectFlipped_hints(cadre, entiere, NSCompositingOperation::SourceOver, 1.0, true, None);
                },
                Dessin::Bulle { fond, filet } => {
                    // Le trait est centré sur le bord : rentré d'un demi-point, il reste entier.
                    let r = NSRect::new(
                        NSPoint::new(cadre.origin.x + 0.5, cadre.origin.y + 0.5),
                        NSSize::new(cadre.size.width - 1.0, cadre.size.height - 1.0),
                    );
                    let forme = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(r, 8.0, 8.0);
                    couleur(*fond).setFill();
                    forme.fill();
                    couleur(*filet).setStroke();
                    forme.stroke();
                }
            }
        }

        #[unsafe(method(mouseDown:))]
        fn souris_appuyee(&self, e: &NSEvent) {
            if e.modifierFlags().contains(NSEventModifierFlags::Control) {
                return self.menu();
            }
            let p = self.convertPoint_fromView(e.locationInWindow(), None);
            self.ivars().appui.set(true);
            self.signaler(Souris::Appui { x: p.x, y: p.y });
        }

        #[unsafe(method(mouseDragged:))]
        fn souris_glissee(&self, _: &NSEvent) {
            if self.ivars().appui.get() {
                self.signaler(Souris::Glisse);
            }
        }

        #[unsafe(method(mouseUp:))]
        fn souris_relachee(&self, _: &NSEvent) {
            if self.ivars().appui.replace(false) {
                self.signaler(Souris::Relache);
            }
        }

        #[unsafe(method(rightMouseDown:))]
        fn droit_appuye(&self, _: &NSEvent) {}

        #[unsafe(method(rightMouseUp:))]
        fn droit_relache(&self, _: &NSEvent) {
            self.menu();
        }
    }
);

impl Vue {
    fn menu(&self) {
        let (x, y) = souris(self.mtm());
        self.signaler(Souris::Menu { x, y });
    }

    /// Le rappel peut fermer le panneau : la vue et le rappel sont gardés jusqu'à son retour.
    fn signaler(&self, s: Souris) {
        let _vue = self.retain();
        let gerer = self.ivars().gerer.clone();
        gerer(s);
    }
}

/// Écrans et zone de travail (sans barre des menus ni Dock) de l'écran principal.
pub struct Ecrans {
    pub ecrans: Vec<Cadre>,
    pub travail: Cadre,
    pub(crate) hauteur: f64,
}

fn cadre(r: NSRect) -> Cadre {
    Cadre { x: r.origin.x, y: r.origin.y, l: r.size.width, h: r.size.height }
}

/// Le premier écran de la liste porte l'origine du repère ; `mainScreen` est celui de la fenêtre active.
pub fn ecrans(mtm: MainThreadMarker) -> Ecrans {
    let liste = NSScreen::screens(mtm).to_vec();
    let hauteur = liste.first().map_or(0.0, |e| e.frame().size.height);
    Ecrans {
        travail: liste.first().map_or(Cadre { x: 0.0, y: 0.0, l: 1280.0, h: 720.0 }, |e| cadre(e.visibleFrame()).retourne(hauteur)),
        ecrans: liste.iter().map(|e| cadre(e.frame()).retourne(hauteur)).collect(),
        hauteur,
    }
}

/// Place de la souris à l'écran.
pub fn souris(mtm: MainThreadMarker) -> (f64, f64) {
    let p = NSEvent::mouseLocation();
    (p.x, ecrans(mtm).hauteur - p.y)
}

/// Fermé à l'abandon de cette valeur.
pub struct Panneau {
    fenetre: Retained<Fenetre>,
    vue: Retained<Vue>,
    mtm: MainThreadMarker,
}

impl Panneau {
    /// Créé caché.
    pub fn nouveau(place: Cadre, gerer: Rc<dyn Fn(Souris)>, mtm: MainThreadMarker) -> Self {
        let r = vers_appkit(place, mtm);
        let masque = NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel;
        let this: Allocated<Fenetre> = Fenetre::alloc(mtm);
        let this = this.set_ivars(());
        // SAFETY : initialiseur désigné de NSPanel, sur le fil principal.
        let fenetre: Retained<Fenetre> = unsafe {
            msg_send![super(this), initWithContentRect: r, styleMask: masque, backing: NSBackingStoreType::Buffered, defer: false]
        };
        let vue = Vue::alloc(mtm).set_ivars(Etat { dessin: RefCell::new(Dessin::Rien), gerer, appui: Cell::new(false) });
        // SAFETY : initialiseur désigné de NSView.
        let vue: Retained<Vue> = unsafe { msg_send![super(vue), initWithFrame: NSRect::new(NSPoint::new(0.0, 0.0), r.size)] };
        // SAFETY : la mémoire est gérée par `Retained`, pas par la fermeture.
        unsafe { fenetre.setReleasedWhenClosed(false) };
        fenetre.setLevel(NSStatusWindowLevel);
        fenetre.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );
        // Un panneau disparaît par défaut dès que son application n'est plus active.
        fenetre.setHidesOnDeactivate(false);
        fenetre.setAnimationBehavior(NSWindowAnimationBehavior::None);
        fenetre.setOpaque(false);
        fenetre.setBackgroundColor(Some(&NSColor::clearColor()));
        fenetre.setHasShadow(false);
        fenetre.setContentView(Some(&vue));
        Self { fenetre, vue, mtm }
    }

    /// Image carrée BGRA prémultipliée, de haut en bas, `cote` pixels de côté.
    pub fn image(&self, bgra: &[u8], cote: usize) -> Result<(), String> {
        if cote == 0 || bgra.len() != cote * cote * 4 {
            return Err(format!("image de {} octets pour {cote} pixels de côté", bgra.len()));
        }
        let donnees = CGDataProvider::with_cf_data(Some(&CFData::from_bytes(bgra)));
        let format = CGBitmapInfo(CGImageAlphaInfo::PremultipliedFirst.0 | CGImageByteOrderInfo::Order32Little.0);
        // SAFETY : les dimensions correspondent aux octets fournis, gardés par `donnees` ; pas de table
        // de décodage.
        let image = unsafe {
            CGImage::new(cote, cote, 8, 32, cote * 4, CGColorSpace::new_device_rgb().as_deref(), format, donnees.as_deref(), std::ptr::null(), true, CGColorRenderingIntent::RenderingIntentDefault)
        }
        .ok_or("image refusée par CoreGraphics")?;
        let image = NSImage::initWithCGImage_size(NSImage::alloc(), &image, self.vue.bounds().size);
        self.dessiner(Dessin::Image(image));
        Ok(())
    }

    pub(crate) fn fond_de_bulle(&self, fond: Couleur, filet: Couleur) {
        self.fenetre.setHasShadow(true);
        self.dessiner(Dessin::Bulle { fond, filet });
    }

    fn dessiner(&self, d: Dessin) {
        *self.vue.ivars().dessin.borrow_mut() = d;
        self.vue.setNeedsDisplay(true);
    }

    pub(crate) fn ajouter(&self, v: &NSView) {
        self.vue.addSubview(v);
    }

    /// Montre ou cache, sans jamais activer l'application.
    pub fn montrer(&self, visible: bool) {
        if visible { self.fenetre.orderFrontRegardless() } else { self.fenetre.orderOut(None) }
    }

    pub fn est_visible(&self) -> bool {
        self.fenetre.isVisible()
    }

    /// Les clics vont à la fenêtre dessous.
    pub fn laisser_passer_les_clics(&self, oui: bool) {
        self.fenetre.setIgnoresMouseEvents(oui);
    }

    pub fn deplacer(&self, x: f64, y: f64) {
        let c = Cadre { x, y, ..self.cadre() };
        self.fenetre.setFrameOrigin(vers_appkit(c, self.mtm).origin);
    }

    pub fn cadre(&self) -> Cadre {
        cadre(self.fenetre.frame()).retourne(ecrans(self.mtm).hauteur)
    }

    /// Pixels par point de l'écran où il se trouve.
    pub fn echelle(&self) -> f64 {
        self.fenetre.backingScaleFactor()
    }

    pub fn numero(&self) -> isize {
        self.fenetre.windowNumber()
    }
}

fn vers_appkit(c: Cadre, mtm: MainThreadMarker) -> NSRect {
    let c = c.retourne(ecrans(mtm).hauteur);
    NSRect::new(NSPoint::new(c.x, c.y), NSSize::new(c.l, c.h))
}

impl Drop for Panneau {
    fn drop(&mut self) {
        // Un clic peut fermer le panneau pendant qu'AppKit lui remet encore cet événement : la fenêtre vit
        // jusqu'à la fin du tour de boucle.
        let _ = Retained::autorelease_ptr(self.fenetre.clone());
        self.fenetre.orderOut(None);
        self.fenetre.close();
    }
}
