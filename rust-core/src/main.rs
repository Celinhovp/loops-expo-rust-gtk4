//! Rust GTK4/Libadwaita application shell, preserving the current desktop layout.

#[cfg(not(feature = "gtk-ui"))]
fn main() {
    eprintln!("Build Loops with --features gtk-ui inside the GNOME Flatpak SDK.");
}

#[cfg(feature = "gtk-ui")]
fn main() {
    use adw::prelude::*;
    use gio::prelude::*;
    use gtk4 as gtk;
    use gtk4::gdk;
    use libadwaita as adw;
    use std::cell::Cell;
    use std::cell::RefCell;
    use std::collections::{HashMap, HashSet};
    use std::rc::Rc;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    };
    use std::time::Duration;

    let app = adw::Application::builder()
        .application_id("org.joinloops.Loops")
        .build();

    app.connect_activate(|app| {
        let provider = gtk::CssProvider::new();
        provider.load_from_data(include_str!("../../gtk4-app/style.css"));
        if let Some(display) = gtk::gdk::Display::default() {
            gtk::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }

        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("Loops")
            .default_width(1280)
            .default_height(820)
            .build();
        window.add_css_class("loops-window");

        let toolbar = adw::ToolbarView::new();
        let header = adw::HeaderBar::new();
        header.set_title_widget(Some(&gtk::Label::new(Some("Loops"))));
        toolbar.add_top_bar(&header);

        let session = Rc::new(RefCell::new(
            loops_core::session_path()
                .ok()
                .and_then(|path| loops_core::load_session(path).ok().flatten()),
        ));
        let preferences = Rc::new(RefCell::new(
            loops_core::preferences_path().ok()
                .and_then(|path| loops_core::load_preferences(path).ok())
                .unwrap_or_default(),
        ));
        if let Some(settings) = gtk::Settings::default() {
            settings.set_gtk_application_prefer_dark_theme(preferences.borrow().theme == "dark");
        }
        let feed_requester = Rc::new(RefCell::new(None::<
            Rc<dyn Fn(loops_core::api::FeedScope, Option<String>, bool)>,
        >));

        let shell = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        shell.add_css_class("loops-shell");
        let dock = gtk::Box::new(gtk::Orientation::Vertical, 8);
        dock.add_css_class("dock-rail");
        dock.set_width_request(60);
        let pages = gtk::Stack::new();
        pages.set_hexpand(true);
        pages.set_vexpand(true);
        pages.set_transition_type(gtk::StackTransitionType::Crossfade);
        let profile_loader_ref = Rc::new(RefCell::new(None::<Rc<dyn Fn(Option<String>)>>));
        let video_open_ref = Rc::new(RefCell::new(None::<Rc<dyn Fn(loops_core::Video)>>));
        let studio_loader_ref = Rc::new(RefCell::new(None::<Rc<dyn Fn()>>));

        let login = gtk::Box::new(gtk::Orientation::Vertical, 16);
        login.set_halign(gtk::Align::Center);
        login.set_valign(gtk::Align::Center);
        login.set_size_request(420, -1);
        login.set_margin_start(24);
        login.set_margin_end(24);
        let login_title = gtk::Label::new(Some("Entre no Loops"));
        login_title.add_css_class("title-1");
        login.append(&login_title);
        let login_subtitle = gtk::Label::new(Some(
            "Conecte seu servidor Fediverse / Pixelfed / Loops para assistir e interagir.",
        ));
        login_subtitle.set_wrap(true);
        login_subtitle.set_justify(gtk::Justification::Center);
        login_subtitle.add_css_class("dim-label");
        login.append(&login_subtitle);
        let server_entry = gtk::Entry::new();
        server_entry.set_text("loops.video");
        server_entry.set_placeholder_text(Some("servidor, ex.: loops.video"));
        server_entry.set_input_purpose(gtk::InputPurpose::Url);
        login.append(&server_entry);
        let login_button = gtk::Button::with_label("Entrar com o navegador");
        login_button.add_css_class("suggested-action");
        login_button.add_css_class("pill");
        login.append(&login_button);
        let login_status = gtk::Label::new(None);
        login_status.set_wrap(true);
        login_status.set_selectable(true);
        login_status.set_justify(gtk::Justification::Center);
        login_status.add_css_class("dim-label");
        login.append(&login_status);
        let login_links = gtk::Box::new(gtk::Orientation::Vertical, 8);
        login_links.set_visible(false);
        let open_link = gtk::Button::with_label("Abrir link no navegador");
        let copy_link = gtk::Button::with_label("Copiar link de autorização");
        login_links.append(&open_link);
        login_links.append(&copy_link);
        login.append(&login_links);
        pages.add_named(&login, Some("Login"));

        let login_busy = Arc::new(AtomicBool::new(false));
        let auth_url = Rc::new(RefCell::new(None::<String>));
        let url_for_open = auth_url.clone();
        open_link.connect_clicked(move |_| {
            if let Some(url) = url_for_open.borrow().as_deref() {
                let _ = gio::AppInfo::launch_default_for_uri(url, None::<&gio::AppLaunchContext>);
            }
        });
        let url_for_copy = auth_url.clone();
        let window_for_copy = window.clone();
        copy_link.connect_clicked(move |_| {
            if let Some(url) = url_for_copy.borrow().as_deref() {
                window_for_copy.clipboard().set_text(url);
            }
        });
        let busy_for_login = login_busy.clone();
        let login_status_for_login = login_status.clone();
        let login_button_for_login = login_button.clone();
        let instance_entry = server_entry.clone();
        let links_for_login = login_links.clone();
        let manual_url_for_login = auth_url.clone();
        let pages_for_login = pages.clone();
        let session_for_login = session.clone();
        let feed_requester_for_login = feed_requester.clone();
        login_button.connect_clicked(move |_| {
            if busy_for_login.swap(true, Ordering::AcqRel) {
                return;
            }
            let instance = match loops_core::oauth::normalize_instance(instance_entry.text().as_str()) {
                Ok(instance) => instance,
                Err(error) => {
                    login_status_for_login.set_text(&error);
                    busy_for_login.store(false, Ordering::Release);
                    return;
                }
            };
            login_button_for_login.set_sensitive(false);
            login_status_for_login.set_text("Conectando ao servidor e registrando aplicativo…");
            let (sender, receiver) = mpsc::channel::<OAuthEvent>();
            let open_sender = sender.clone();
            std::thread::spawn(move || {
                let result = loops_core::oauth::complete_login(&instance, move |url| {
                    let _ = open_sender.send(OAuthEvent::OpenUrl(url));
                });
                let _ = sender.send(OAuthEvent::Finished(result));
            });

            let status = login_status_for_login.clone();
            let button = login_button_for_login.clone();
            let busy = busy_for_login.clone();
            let links = links_for_login.clone();
            let manual_url = manual_url_for_login.clone();
            let stack = pages_for_login.clone();
            let saved_session = session_for_login.clone();
            let feed_requester = feed_requester_for_login.clone();
            glib::timeout_add_local(Duration::from_millis(100), move || {
                loop {
                    match receiver.try_recv() {
                        Ok(OAuthEvent::OpenUrl(url)) => {
                            *manual_url.borrow_mut() = Some(url.clone());
                            links.set_visible(true);
                            status.set_text("Navegador aberto. Autorize o Loops; o retorno será recebido automaticamente.");
                            if let Err(error) = gio::AppInfo::launch_default_for_uri(
                                &url,
                                None::<&gio::AppLaunchContext>,
                            ) {
                                status.set_text(&format!("Não consegui abrir o navegador: {error}. Use o botão abaixo para abrir o link."));
                            }
                        }
                        Ok(OAuthEvent::Finished(Ok(session_data))) => {
                            let saved = loops_core::session_path()
                                .and_then(|path| loops_core::save_session(path, &session_data));
                            match saved {
                                Ok(()) => {
                                    let name = session_data.account.as_ref()
                                        .map(|account| account.display_name.as_str())
                                        .filter(|name| !name.is_empty())
                                        .unwrap_or("sua conta");
                                    status.set_text(&format!("Login concluído para {name}."));
                                    *saved_session.borrow_mut() = Some(session_data);
                                    stack.set_visible_child_name("Home");
                                    if let Some(load_feed) = feed_requester.borrow().as_ref() {
                                        load_feed(loops_core::api::FeedScope::ForYou, None, false);
                                    }
                                }
                                Err(error) => status.set_text(&format!("Login concluído, mas não foi possível salvar a sessão: {error}")),
                            }
                            busy.store(false, Ordering::Release);
                            button.set_sensitive(true);
                            return glib::ControlFlow::Break;
                        }
                        Ok(OAuthEvent::Finished(Err(error))) => {
                            status.set_text(&format!("Não foi possível concluir o login: {error}"));
                            busy.store(false, Ordering::Release);
                            button.set_sensitive(true);
                            return glib::ControlFlow::Break;
                        }
                        Err(mpsc::TryRecvError::Empty) => break,
                        Err(mpsc::TryRecvError::Disconnected) => {
                            status.set_text("O processo de login foi encerrado inesperadamente.");
                            busy.store(false, Ordering::Release);
                            button.set_sensitive(true);
                            return glib::ControlFlow::Break;
                        }
                    }
                }
                glib::ControlFlow::Continue
            });
        });

        let header_tabs = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        header_tabs.set_halign(gtk::Align::Center);
        header_tabs.add_css_class("header-tab-bar");
        let mut feed_tabs = Vec::new();
        for (label, scope) in [
            ("👥 Following", loops_core::api::FeedScope::Following),
            ("📍 Local", loops_core::api::FeedScope::Local),
            ("🔥 For You", loops_core::api::FeedScope::ForYou),
        ] {
            let tab = gtk::Button::with_label(label);
            tab.add_css_class("header-tab-btn");
            header_tabs.append(&tab);
            feed_tabs.push((tab, scope));
        }
        let feed = gtk::Box::new(gtk::Orientation::Vertical, 0);
        feed.add_css_class("feed-layout");
        feed.append(&header_tabs);
        let feed_columns = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        feed_columns.set_vexpand(true);

        // ── Centre video area: outer box ────────────────────────────────────
        let video = gtk::Box::new(gtk::Orientation::Vertical, 0);
        video.set_hexpand(true);
        video.set_vexpand(true);
        video.add_css_class("video-area");

        // Overlay carries the player + all floating overlays
        let video_overlay = gtk::Overlay::new();
        video_overlay.set_hexpand(true);
        video_overlay.set_vexpand(true);

        // The video frame holds the GtkVideo and receives gesture controllers
        let video_frame = gtk::Box::new(gtk::Orientation::Vertical, 0);
        video_frame.set_hexpand(true);
        video_frame.set_vexpand(true);
        video_overlay.set_child(Some(&video_frame));

        let player = gtk::Picture::new();
        player.set_hexpand(true);
        player.set_vexpand(true);
        player.set_can_shrink(true);
        player.set_keep_aspect_ratio(true);
        player.add_css_class("video-area");
        let active_stream: Rc<RefCell<Option<gtk::MediaFile>>> = Rc::new(RefCell::new(None));
        video_frame.append(&player);

        // ── Overlay: large centre play button (shown when paused) ────────────
        let play_overlay_btn = gtk::Button::new();
        play_overlay_btn.set_icon_name("media-playback-start-symbolic");
        play_overlay_btn.add_css_class("play-overlay-circle");
        play_overlay_btn.set_halign(gtk::Align::Center);
        play_overlay_btn.set_valign(gtk::Align::Center);
        play_overlay_btn.set_visible(false);
        video_overlay.add_overlay(&play_overlay_btn);

        // ── Overlay: status label (top-centre) ───────────────────────────────
        let feed_status = gtk::Label::new(None);
        feed_status.set_halign(gtk::Align::Center);
        feed_status.set_valign(gtk::Align::Start);
        feed_status.set_margin_top(12);
        feed_status.add_css_class("dim-label");
        feed_status.set_visible(false);
        video_overlay.add_overlay(&feed_status);

        // ── Overlay: bottom-left info box (author + caption) ─────────────────
        let info_box = gtk::Box::new(gtk::Orientation::Vertical, 4);
        info_box.set_halign(gtk::Align::Start);
        info_box.set_valign(gtk::Align::End);
        info_box.set_margin_start(16);
        info_box.set_margin_bottom(72); // above controls bar
        let feed_author = gtk::Label::new(Some("Loops"));
        feed_author.set_halign(gtk::Align::Start);
        feed_author.add_css_class("title-3");
        feed_author.set_max_width_chars(30);
        feed_author.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let feed_caption = gtk::Label::new(None);
        feed_caption.set_wrap(true);
        feed_caption.set_halign(gtk::Align::Start);
        feed_caption.set_max_width_chars(32);
        feed_caption.set_lines(3);
        feed_caption.set_ellipsize(gtk::pango::EllipsizeMode::End);
        info_box.append(&feed_author);
        info_box.append(&feed_caption);
        video_overlay.add_overlay(&info_box);

        // ── Overlay: floating controls bar (bottom) ──────────────────────────
        let controls_bar = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        controls_bar.add_css_class("video-controls-bar");
        controls_bar.set_valign(gtk::Align::End);
        controls_bar.set_hexpand(true);

        let play_pause = gtk::Button::new();
        play_pause.set_icon_name("media-playback-pause-symbolic");
        play_pause.add_css_class("video-control-btn");
        controls_bar.append(&play_pause);

        let lbl_time_pos = gtk::Label::new(Some("0:00"));
        lbl_time_pos.add_css_class("time-label");
        controls_bar.append(&lbl_time_pos);

        let progress_scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 100.0, 1.0);
        progress_scale.set_hexpand(true);
        progress_scale.set_draw_value(false);
        controls_bar.append(&progress_scale);

        let lbl_time_dur = gtk::Label::new(Some("0:00"));
        lbl_time_dur.add_css_class("time-label");
        controls_bar.append(&lbl_time_dur);

        let mute_video = gtk::Button::new();
        mute_video.set_icon_name(if preferences.borrow().muted { "audio-volume-muted-symbolic" } else { "audio-volume-high-symbolic" });
        mute_video.add_css_class("video-control-btn");
        controls_bar.append(&mute_video);

        let download_btn = gtk::Button::new();
        download_btn.set_icon_name("document-save-symbolic");
        download_btn.set_tooltip_text(Some("Baixar vídeo"));
        download_btn.add_css_class("video-control-btn");
        controls_bar.append(&download_btn);

        let fullscreen_btn = gtk::Button::new();
        fullscreen_btn.set_icon_name("view-fullscreen-symbolic");
        fullscreen_btn.set_tooltip_text(Some("Tela cheia"));
        fullscreen_btn.add_css_class("video-control-btn");
        controls_bar.append(&fullscreen_btn);

        // Nav: previous and next hidden buttons (used by scroll/keyboard)
        let previous_video = gtk::Button::new();
        let next_video = gtk::Button::new();

        video_overlay.add_overlay(&controls_bar);
        video.append(&video_overlay);

        let interactions = gtk::Box::new(gtk::Orientation::Vertical, 12);
        interactions.set_width_request(360);
        interactions.set_vexpand(true);
        interactions.add_css_class("interaction-panel");
        interactions.append(&gtk::Label::new(Some("Comentários e interações")));
        let active_video = Rc::new(RefCell::new(None::<loops_core::Video>));
        let mpris_ref = Rc::new(RefCell::new(None::<Rc<MprisService>>));
        {
            let stream_ref = active_stream.clone();
            let play_btn = play_pause.clone();
            let overlay_btn = play_overlay_btn.clone();
            let mpris = mpris_ref.clone();
            pages.connect_visible_child_name_notify(move |stack| {
                if stack.visible_child_name().as_deref() != Some("Home") {
                    if let Some(stream) = stream_ref.borrow().as_ref() {
                        if stream.is_playing() {
                            stream.pause();
                            play_btn.set_icon_name("media-playback-start-symbolic");
                            overlay_btn.set_visible(true);
                            if let Some(service) = mpris.borrow().as_ref() {
                                service.emit_player_state();
                            }
                        }
                    }
                }
            });
        }
        let (comment_sender, comment_receiver) = mpsc::channel::<CommentEvent>();
        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        actions.add_css_class("action-row");
        let like_button = gtk::Button::with_label("♡ Like");
        like_button.add_css_class("action-card-btn");
        like_button.set_hexpand(true);
        let share_button = gtk::Button::with_label("↗ Share");
        share_button.add_css_class("action-card-btn");
        share_button.set_hexpand(true);
        let follow_button = gtk::Button::with_label("🔔 Sub");
        follow_button.add_css_class("action-card-btn");
        follow_button.set_hexpand(true);
        let profile_button = gtk::Button::with_label("👤 Profile");
        profile_button.add_css_class("action-card-btn");
        profile_button.set_hexpand(true);
        let save_button = gtk::Button::with_label("☆ Save");
        save_button.add_css_class("action-card-btn");
        save_button.set_hexpand(true);
        actions.append(&like_button);
        actions.append(&share_button);
        actions.append(&follow_button);
        actions.append(&profile_button);
        actions.append(&save_button);
        interactions.append(&actions);
        let comments_scroll = gtk::ScrolledWindow::new();
        comments_scroll.set_vexpand(true);
        let comments_box = gtk::Box::new(gtk::Orientation::Vertical, 8);
        comments_scroll.set_child(Some(&comments_box));
        interactions.append(&comments_scroll);
        let comment_status = gtk::Label::new(None);
        comment_status.set_wrap(true);
        comment_status.add_css_class("dim-label");
        interactions.append(&comment_status);
        let comment_entry = gtk::Entry::new();
        comment_entry.set_placeholder_text(Some("Adicione um comentário…"));
        let composer = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        comment_entry.set_hexpand(true);
        let gif_button = gtk::Button::with_label("GIF");
        composer.append(&comment_entry);
        composer.append(&gif_button);
        let post_comment_button = gtk::Button::with_label("Publicar");
        post_comment_button.add_css_class("suggested-action");
        composer.append(&post_comment_button);
        interactions.append(&composer);
        feed_columns.append(&video);
        feed_columns.append(&interactions);
        feed.append(&feed_columns);
        pages.add_named(&feed, Some("Home"));

        let search_page = gtk::Box::new(gtk::Orientation::Vertical, 12);
        search_page.set_margin_top(24);
        search_page.set_margin_start(28);
        search_page.set_margin_end(28);
        search_page.set_vexpand(true);
        search_page.append(&gtk::Label::new(Some("Pesquisar Loops")));
        let search_entry = gtk::Entry::new();
        search_entry.set_placeholder_text(Some("Usuários, vídeos ou #hashtags"));
        search_page.append(&search_entry);
        let filter_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let filter = Rc::new(RefCell::new("all".to_string()));
        let mut filter_buttons = Vec::new();
        for (i, (label, value)) in [("Tudo", "all"), ("Usuários", "users"), ("Vídeos", "videos"), ("Hashtags", "hashtags")].into_iter().enumerate() {
            let button = gtk::Button::with_label(label);
            button.add_css_class("tag-pill");
            if i == 0 {
                button.add_css_class("active");
            }
            filter_row.append(&button);
            filter_buttons.push((button, value.to_owned()));
        }
        let search_button = gtk::Button::with_label("Pesquisar");
        filter_row.append(&search_button);
        search_page.append(&filter_row);
        let search_status = gtk::Label::new(None);
        search_status.set_halign(gtk::Align::Start);
        search_status.add_css_class("dim-label");
        search_page.append(&search_status);
        let search_scroll = gtk::ScrolledWindow::new();
        search_scroll.set_vexpand(true);
        let search_results = gtk::Box::new(gtk::Orientation::Vertical, 8);
        search_scroll.set_child(Some(&search_results));
        search_page.append(&search_scroll);
        pages.add_named(&search_page, Some("Search"));
        let (search_sender, search_receiver) = mpsc::channel::<SearchEvent>();
        for (button, key) in &filter_buttons {
            let current_filter = filter.clone();
            let peers = filter_buttons.clone();
            let entry = search_entry.clone();
            let k = key.clone();
            button.connect_clicked(move |_| {
                for (other_btn, other_k) in &peers {
                    if other_k == &k {
                        other_btn.add_css_class("active");
                    } else {
                        other_btn.remove_css_class("active");
                    }
                }
                *current_filter.borrow_mut() = k.clone();
                entry.emit_activate();
            });
        }
        {
            let entry = search_entry.clone();
            let current_filter = filter.clone();
            let session = session.clone();
            let sender = search_sender.clone();
            let status = search_status.clone();
            let results = search_results.clone();
            let perform = Rc::new(move || {
                let query = entry.text().trim().to_owned();
                if query.is_empty() { status.set_text("Digite algo para pesquisar."); return; }
                let Some(session) = session.borrow().clone() else { status.set_text("Entre para pesquisar."); return; };
                status.set_text("Pesquisando…");
                let mut child = results.first_child();
                while let Some(row) = child { child = row.next_sibling(); results.remove(&row); }
                let sender = sender.clone();
                let filter = current_filter.borrow().clone();
                std::thread::spawn(move || {
                    let _ = sender.send(SearchEvent(loops_core::api::search(&session, &query, &filter)));
                });
            });
            let callback = perform.clone();
            search_button.connect_clicked(move |_| callback());
            search_entry.connect_activate(move |_| perform());
        }
        {
            let status = search_status.clone();
            let results = search_results.clone();
            let profile_loader = profile_loader_ref.clone();
            let video_open = video_open_ref.clone();
            let pages_nav = pages.clone();
            glib::timeout_add_local(Duration::from_millis(100), move || {
                loop {
                    match search_receiver.try_recv() {
                        Ok(SearchEvent(Ok(found))) => {
                            let count = found.accounts.len() + found.videos.len() + found.hashtags.len();
                            status.set_text(if count == 0 { "Nenhum resultado encontrado." } else { "Resultados encontrados." });
                            for account in found.accounts {
                                let card = gtk::Box::new(gtk::Orientation::Horizontal, 10);
                                card.add_css_class("comment-card");

                                let avatar = make_avatar(account.avatar.as_deref(), 36);
                                card.append(&avatar);

                                let ubox = gtk::Box::new(gtk::Orientation::Vertical, 2);
                                ubox.set_hexpand(true);
                                let name = if account.display_name.is_empty() { account.username.clone() } else { account.display_name.clone() };
                                let name_lbl = gtk::Label::new(Some(&name));
                                name_lbl.set_halign(gtk::Align::Start);
                                name_lbl.add_css_class("heading");
                                ubox.append(&name_lbl);

                                let user_lbl = gtk::Label::new(Some(&format!("@{}", account.username)));
                                user_lbl.set_halign(gtk::Align::Start);
                                user_lbl.add_css_class("dim-label");
                                ubox.append(&user_lbl);
                                card.append(&ubox);

                                let btn_f = gtk::Button::with_label("Ver perfil");
                                btn_f.add_css_class("pill");
                                let loader = profile_loader.clone();
                                let account_id = account.id.clone();
                                let pages_ref = pages_nav.clone();
                                btn_f.connect_clicked(move |_| {
                                    if let Some(load) = loader.borrow().as_ref() {
                                        load(Some(account_id.clone()));
                                    }
                                    pages_ref.set_visible_child_name("Profile");
                                });
                                card.append(&btn_f);
                                results.append(&card);
                            }
                            if !found.videos.is_empty() {
                                let vheading = gtk::Label::new(Some("Vídeos"));
                                vheading.set_halign(gtk::Align::Start);
                                vheading.add_css_class("heading");
                                results.append(&vheading);

                                let vflow = gtk::FlowBox::new();
                                vflow.set_selection_mode(gtk::SelectionMode::None);
                                vflow.set_min_children_per_line(3);
                                vflow.set_max_children_per_line(6);
                                vflow.set_homogeneous(true);
                                for video in found.videos {
                                    let card = gtk::Box::new(gtk::Orientation::Vertical, 6);
                                    card.set_size_request(155, -1);
                                    let overlay = gtk::Overlay::new();
                                    let picture = gtk::Picture::new();
                                    picture.set_size_request(155, 180);
                                    picture.set_can_shrink(true);
                                    picture.set_keep_aspect_ratio(true);
                                    picture.add_css_class("profile-video-thumb");
                                    overlay.set_child(Some(&picture));
                                    let play_icon = gtk::Image::from_icon_name("media-playback-start-symbolic");
                                    play_icon.set_pixel_size(28);
                                    play_icon.set_halign(gtk::Align::Center);
                                    play_icon.set_valign(gtk::Align::Center);
                                    play_icon.add_css_class("video-play-overlay-icon");
                                    overlay.add_overlay(&play_icon);
                                    let aspect = gtk::AspectFrame::new(0.5, 0.5, 1.0, false);
                                    aspect.set_child(Some(&overlay));
                                    card.append(&aspect);

                                    let cap_text = if video.caption.is_empty() {
                                        video.author_name.as_str()
                                    } else {
                                        video.caption.as_str()
                                    };
                                    let cap_lbl = gtk::Label::new(Some(cap_text));
                                    cap_lbl.set_halign(gtk::Align::Center);
                                    cap_lbl.set_max_width_chars(22);
                                    cap_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
                                    cap_lbl.add_css_class("video-grid-title");
                                    card.append(&cap_lbl);

                                    let stats_lbl = gtk::Label::new(Some(&format!(
                                        "▶ {}  ♥ {}  💬 {}",
                                        format_views(video.views_count),
                                        format_views(video.likes_count),
                                        format_views(video.comments_count)
                                    )));
                                    stats_lbl.add_css_class("video-grid-views");
                                    card.append(&stats_lbl);

                                    if let Some(url) = video.thumbnail.clone() {
                                        let pic = picture.clone();
                                        let key = format!("search_thumb_{}", video.id);
                                        load_image_async(url, key, move |path| {
                                            pic.set_file(Some(&gio::File::for_path(&path)));
                                        });
                                    }

                                    let row = gtk::Button::new();
                                    row.add_css_class("flat");
                                    row.add_css_class("video-grid-btn");
                                    row.set_child(Some(&card));
                                    let open = video_open.clone();
                                    row.connect_clicked(move |_| {
                                        if let Some(open) = open.borrow().as_ref() { open(video.clone()); }
                                    });
                                    vflow.insert(&row, -1);
                                }
                                results.append(&vflow);
                            }
                            for tag in found.hashtags {
                                let row = gtk::Label::new(Some(&format!("# {tag}")));
                                row.set_halign(gtk::Align::Start);
                                row.add_css_class("comment-card");
                                results.append(&row);
                            }
                        }
                        Ok(SearchEvent(Err(error))) => status.set_text(&format!("Falha na pesquisa: {error}")),
                        Err(mpsc::TryRecvError::Empty) => break,
                        Err(mpsc::TryRecvError::Disconnected) => return glib::ControlFlow::Break,
                    }
                }
                glib::ControlFlow::Continue
            });
        }

        {
            let active = active_video.clone();
            let session = session.clone();
            let sender = comment_sender.clone();
            let button = like_button.clone();
            like_button.connect_clicked(move |_| {
                let update = {
                    let mut current = active.borrow_mut();
                    current.as_mut().map(|video| {
                        video.is_liked = !video.is_liked;
                        (video.id.clone(), video.is_liked)
                    })
                };
                let Some((video_id, liked)) = update else { return; };
                button.set_label(if liked { "♥ Curtido" } else { "♡ Curtir" });
                let Some(session) = session.borrow().clone() else { return; };
                let sender = sender.clone();
                std::thread::spawn(move || {
                    if let Err(error) = loops_core::api::set_video_liked(&session, &video_id, liked) {
                        let _ = sender.send(CommentEvent::ActionStatus(error));
                    }
                });
            });
        }
        {
            let active = active_video.clone();
            let session = session.clone();
            let sender = comment_sender.clone();
            let button = save_button.clone();
            save_button.connect_clicked(move |_| {
                let update = {
                    let mut current = active.borrow_mut();
                    current.as_mut().map(|video| {
                        video.is_bookmarked = !video.is_bookmarked;
                        (video.id.clone(), video.is_bookmarked)
                    })
                };
                let Some((video_id, saved)) = update else { return; };
                button.set_label(if saved { "★ Salvo" } else { "☆ Salvar" });
                let Some(session) = session.borrow().clone() else { return; };
                let sender = sender.clone();
                std::thread::spawn(move || {
                    if let Err(error) = loops_core::api::set_video_bookmarked(&session, &video_id, saved) {
                        let _ = sender.send(CommentEvent::ActionStatus(error));
                    }
                });
            });
        }
        {
            let active = active_video.clone();
            let session = session.clone();
            let window = window.clone();
            let status = comment_status.clone();
            share_button.connect_clicked(move |_| {
                let Some(video) = active.borrow().clone() else { return; };
                let instance = session.borrow().as_ref().map(|s| s.instance.clone()).unwrap_or_else(|| "loops.video".to_string());
                let url = format!("https://{}/p/{}", instance, video.id);
                window.clipboard().set_text(&url);
                status.set_text("Link do vídeo copiado para a área de transferência!");
            });
        }
        {
            let active = active_video.clone();
            let profile_loader = profile_loader_ref.clone();
            let stack = pages.clone();
            profile_button.connect_clicked(move |_| {
                let Some(video) = active.borrow().clone() else { return; };
                let author_id = video.account.as_ref().map(|a| a.id.clone());
                if let Some(load) = profile_loader.borrow().as_ref() {
                    load(author_id);
                }
                stack.set_visible_child_name("Profile");
            });
        }
        {
            let active = active_video.clone();
            let session = session.clone();
            let sender = comment_sender.clone();
            let button = follow_button.clone();
            follow_button.connect_clicked(move |_| {
                    let update = {
                    let mut current = active.borrow_mut();
                    current.as_mut().and_then(|video| {
                            let account = video.account.as_ref()?;
                        if account.id.is_empty() { return None; }
                        video.author_following = !video.author_following;
                        Some((account.id.clone(), video.author_following))
                    })
                };
                let Some((account_id, following)) = update else { return; };
                button.set_label(if following { "✓ Seguindo" } else { "🔔 Seguir" });
                let Some(session) = session.borrow().clone() else { return; };
                let sender = sender.clone();
                std::thread::spawn(move || {
                    if let Err(error) = loops_core::api::set_account_following(&session, &account_id, following) {
                        let _ = sender.send(CommentEvent::ActionStatus(error));
                    }
                });
            });
        }
        {
            let active = active_video.clone();
            let session = session.clone();
            let sender = comment_sender.clone();
            let entry = comment_entry.clone();
            let button = post_comment_button.clone();
            post_comment_button.connect_clicked(move |_| {
                let text = entry.text().trim().to_owned();
                if text.is_empty() { return; }
                let Some(video) = active.borrow().clone() else { return; };
                let Some(session) = session.borrow().clone() else { return; };
                entry.set_sensitive(false);
                button.set_sensitive(false);
                entry.set_text("");
                let sender = sender.clone();
                std::thread::spawn(move || {
                    let result = loops_core::api::post_comment(&session, &video.id, &text);
                    let _ = sender.send(CommentEvent::PostFinished(result));
                    if let Ok(comments) = loops_core::api::fetch_comments(&session, &video.id) {
                        let _ = sender.send(CommentEvent::CommentsLoaded(video.id, Ok(comments)));
                    }
                });
            });
        }
        {
            let active = active_video.clone();
            let session = session.clone();
            let parent = window.clone();
            let comments = comment_sender.clone();
            gif_button.connect_clicked(move |_| {
                let Some(video) = active.borrow().clone() else { return; };
                let Some(session_data) = session.borrow().clone() else { return; };
                let picker = gtk::Window::builder().transient_for(&parent).modal(true).title("Escolher GIF").default_width(500).default_height(600).build();
                let body = gtk::Box::new(gtk::Orientation::Vertical,8);body.set_margin_top(12);body.set_margin_bottom(12);body.set_margin_start(12);body.set_margin_end(12);
                let search=gtk::Entry::new();search.set_placeholder_text(Some("Buscar GIFs…"));body.append(&search);
                let status=gtk::Label::new(Some("Carregando GIFs…"));status.set_halign(gtk::Align::Start);body.append(&status);
                let scroll=gtk::ScrolledWindow::new();scroll.set_vexpand(true);let grid=gtk::FlowBox::new();grid.set_selection_mode(gtk::SelectionMode::None);grid.set_min_children_per_line(2);grid.set_max_children_per_line(4);grid.set_homogeneous(true);scroll.set_child(Some(&grid));body.append(&scroll);picker.set_child(Some(&body));picker.present();
                let (sender,receiver)=mpsc::channel::<GifSearchEvent>();
                let query_entry=search.clone();let sender_for_search=sender.clone();let session_for_search=session_data.clone();
                let fetch:Rc<dyn Fn(String)>=Rc::new(move|query|{let session=session_for_search.clone();let sender=sender_for_search.clone();std::thread::spawn(move||{let result=loops_core::api::fetch_gifs(&session,&query);let _=sender.send(GifSearchEvent(query,result));});});
                let fetch_search=fetch.clone();search.connect_activate(move|entry|fetch_search(entry.text().trim().to_owned()));
                let fetch_changed=fetch.clone();search.connect_changed(move|entry|fetch_changed(entry.text().trim().to_owned()));
                let fetch_initial=fetch.clone();fetch_initial(String::new());
                let grid_poll=grid.clone();let status_poll=status.clone();let session_poll=session_data.clone();let video_id=video.id.clone();let comment_sender=comments.clone();let picker_poll=picker.clone();let query_poll=query_entry.clone();
                glib::timeout_add_local(Duration::from_millis(100),move||{
                    loop{match receiver.try_recv(){
                        Ok(GifSearchEvent(query,Ok(items))) if query_poll.text().trim()==query=>{
                            while let Some(child)=grid_poll.first_child(){grid_poll.remove(&child);}
                            status_poll.set_text(if items.is_empty(){"Nenhum GIF encontrado."}else{"Selecione um GIF para publicar."});
                            for gif in items{
                                let full=gif.get("full").cloned().unwrap_or_default();let preview=gif.get("preview").cloned().unwrap_or_default();let webm=gif.get("webm").cloned().unwrap_or_default();let mp4=gif.get("mp4").cloned().unwrap_or_default();
                                let url=webm.get("url").and_then(serde_json::Value::as_str).or_else(||mp4.get("url").and_then(serde_json::Value::as_str)).or_else(||preview.get("url").and_then(serde_json::Value::as_str)).or_else(||full.get("url").and_then(serde_json::Value::as_str)).or_else(||gif.get("url").and_then(serde_json::Value::as_str)).unwrap_or("");
                                let button=gtk::Button::new();button.add_css_class("flat");button.set_size_request(180,180);
                                if url.starts_with("https://")||url.starts_with("http://"){
                                    let pic=gtk::Picture::new();pic.set_size_request(160,160);pic.set_can_shrink(true);pic.set_keep_aspect_ratio(true);
                                    let p = pic.clone();
                                    let gif_url = url.to_owned();
                                    let gif_id = gif.get("id").and_then(serde_json::Value::as_str).unwrap_or("g").to_owned();
                                    load_media_async(gif_url, format!("gif_{gif_id}"), move |local_path| {
                                        let media_file = gtk::MediaFile::for_file(&gio::File::for_path(&local_path));
                                        media_file.set_loop(true);
                                        media_file.set_muted(true);
                                        media_file.play();
                                        p.set_paintable(Some(&media_file));
                                    });
                                    button.set_child(Some(&pic));
                                } else { button.set_child(Some(&gtk::Label::new(Some("GIF")))); }
                                let item_payload=serde_json::json!({"id":gif.get("id"),"slug":gif.get("slug").and_then(serde_json::Value::as_str).unwrap_or(""),"title":gif.get("title").and_then(serde_json::Value::as_str).unwrap_or(""),"width":gif.get("width").and_then(serde_json::Value::as_u64).unwrap_or(0),"height":gif.get("height").and_then(serde_json::Value::as_u64).unwrap_or(0),"full":{"url":full.get("url").or_else(||preview.get("url")).cloned().unwrap_or(serde_json::Value::Null)},"mp4":{"url":mp4.get("url").cloned().unwrap_or(serde_json::Value::Null)},"webm":{"url":webm.get("url").cloned().unwrap_or(serde_json::Value::Null)},"preview":{"url":preview.get("url").cloned().unwrap_or(serde_json::Value::Null)}});
                                let session=session_poll.clone();let id=video_id.clone();let sender=comment_sender.clone();let dialog=picker_poll.clone();
                                button.connect_clicked(move|button|{button.set_sensitive(false);let session=session.clone();let id=id.clone();let sender=sender.clone();let payload=item_payload.clone();dialog.close();std::thread::spawn(move||{match loops_core::api::post_gif_comment(&session,&id,&payload){Ok(())=>{if let Ok(comments)=loops_core::api::fetch_comments(&session,&id){let _=sender.send(CommentEvent::CommentsLoaded(id,Ok(comments)));}},Err(error)=>{let _=sender.send(CommentEvent::ActionStatus(error));}}});});
                                grid_poll.insert(&button,-1);
                            }
                        }
                        Ok(GifSearchEvent(_,Err(error)))=>status_poll.set_text(&format!("Falha ao carregar GIFs: {error}")),
                        Ok(_)=>continue,
                        Err(mpsc::TryRecvError::Empty)=>break,
                        Err(mpsc::TryRecvError::Disconnected)=>return glib::ControlFlow::Break,
                    }}
                    glib::ControlFlow::Continue
                });
            });
        }

        let feed_videos = Rc::new(RefCell::new(Vec::<loops_core::Video>::new()));
        let feed_index = Rc::new(Cell::new(0usize));
        let active_scope = Rc::new(Cell::new(loops_core::api::FeedScope::ForYou));
        let feed_cursor = Rc::new(RefCell::new(None::<String>));
        let request_id = Rc::new(Cell::new(0u64));
        let loading_feed = Rc::new(Cell::new(false));
        let (feed_sender, feed_receiver) = mpsc::channel::<FeedEvent>();
        let feed_loader: Rc<dyn Fn(loops_core::api::FeedScope, Option<String>, bool)> = {
            let session = session.clone();
            let sender = feed_sender.clone();
            let status = feed_status.clone();
            let active = active_scope.clone();
            let request_id = request_id.clone();
            let loading = loading_feed.clone();
            Rc::new(move |scope, cursor, append| {
                active.set(scope);
                let id = request_id.get().wrapping_add(1);
                request_id.set(id);
                loading.set(true);
                let Some(session_data) = session.borrow().clone() else {
                    status.set_text("Entre para carregar seu feed.");
                    status.set_visible(true);
                    loading.set(false);
                    return;
                };
                status.set_text(if append { "Carregando mais vídeos…" } else { "Carregando vídeos…" });
                status.set_visible(true);
                let sender = sender.clone();
                std::thread::spawn(move || {
                    let result = loops_core::api::fetch_feed(&session_data, scope, cursor.as_deref());
                    let _ = sender.send(FeedEvent { scope, request_id: id, append, result });
                });
            })
        };
        *feed_requester.borrow_mut() = Some(feed_loader.clone());

        let (detail_sender, detail_receiver) = mpsc::channel::<Result<loops_core::Video, String>>();
        let render_video: Rc<dyn Fn(usize)> = {
            let videos = feed_videos.clone();
            let current_video = active_video.clone();
            let player = player.clone();
            let stream_ref = active_stream.clone();
            let author = feed_author.clone();
            let caption = feed_caption.clone();
            let status = feed_status.clone();
            let play_btn = play_pause.clone();
            let overlay_btn = play_overlay_btn.clone();
            let prefs = preferences.clone();
            let mpris = mpris_ref.clone();
            let detail_tx = detail_sender.clone();
            let like_button = like_button.clone();
            let follow_button = follow_button.clone();
            let save_button = save_button.clone();
            let profile_button = profile_button.clone();
            let session = session.clone();
            let sender = comment_sender.clone();
            let comments_box = comments_box.clone();
            let comment_status = comment_status.clone();
            Rc::new(move |index| {
                let Some(item) = videos.borrow().get(index).cloned() else {
                    if let Some(old) = stream_ref.borrow_mut().take() {
                        old.pause();
                    }
                    player.set_paintable(None::<&gtk::gdk::Paintable>);
                    return;
                };
                play_btn.set_icon_name("media-playback-pause-symbolic");
                overlay_btn.set_visible(false);
                if let Some(url) = item.video_url.as_deref() {
                    let url_str = url.to_owned();
                    let vid_id = item.id.clone();
                    let p = player.clone();
                    let s_ref = stream_ref.clone();
                    let prefs_inner = prefs.clone();
                    let mpris_inner = mpris.clone();
                    let expected_id = item.id.clone();
                    let active_vid_check = current_video.clone();
                    load_media_async(url_str, format!("feed_{vid_id}"), move |local_path| {
                        if active_vid_check.borrow().as_ref().map(|v| v.id.as_str()) != Some(expected_id.as_str()) {
                            return;
                        }
                        if let Some(old) = s_ref.borrow_mut().take() {
                            old.pause();
                        }
                        let media_file = gtk::MediaFile::for_file(&gio::File::for_path(&local_path));
                        let muted = prefs_inner.borrow().muted;
                        media_file.set_loop(true);
                        media_file.set_muted(muted);
                        media_file.set_volume(1.0);
                        let prefs_prep = prefs_inner.clone();
                        media_file.connect_prepared_notify(move |mf| {
                            mf.set_muted(prefs_prep.borrow().muted);
                            mf.set_volume(1.0);
                        });
                        media_file.play();
                        p.set_paintable(Some(&media_file));
                        *s_ref.borrow_mut() = Some(media_file);
                        if let Some(service) = mpris_inner.borrow().as_ref() {
                            service.emit_player_state();
                        }
                    });
                    status.set_text("");
                    status.set_visible(false);
                } else {
                    if let Some(old) = stream_ref.borrow_mut().take() {
                        old.pause();
                    }
                    player.set_paintable(None::<&gtk::gdk::Paintable>);
                    status.set_text("Carregando vídeo…");
                    status.set_visible(true);
                    if let Some(session_data) = session.borrow().clone() {
                        let vid_id = item.id.clone();
                        let tx = detail_tx.clone();
                        std::thread::spawn(move || {
                            let _ = tx.send(loops_core::api::fetch_video_detail(&session_data, &vid_id));
                        });
                    }
                }
                author.set_text(&item.author_name);
                caption.set_text(&item.caption);
                like_button.set_label(if item.is_liked { "♥ Like" } else { "♡ Like" });
                follow_button.set_label(if item.author_following { "✓ Sub" } else { "🔔 Sub" });
                save_button.set_label(if item.is_bookmarked { "★ Save" } else { "☆ Save" });
                profile_button.set_sensitive(item.account.is_some() || !item.author_name.is_empty());
                *current_video.borrow_mut() = Some(item.clone());
                if let Some(service) = mpris.borrow().as_ref() {
                    service.emit_player_state();
                }
                comment_status.set_text("Carregando comentários…");
                let mut child = comments_box.first_child();
                while let Some(row) = child {
                    child = row.next_sibling();
                    comments_box.remove(&row);
                }
                if let Some(session) = session.borrow().clone() {
                    let video_id = item.id.clone();
                    let sender = sender.clone();
                    std::thread::spawn(move || {
                        let result = loops_core::api::fetch_comments(&session, &video_id);
                        let _ = sender.send(CommentEvent::CommentsLoaded(video_id, result));
                    });
                }
            })
        };
        {
            let videos = feed_videos.clone();
            let index = feed_index.clone();
            let current = active_video.clone();
            let renderer = render_video.clone();
            let status = feed_status.clone();
            glib::timeout_add_local(Duration::from_millis(100), move || {
                loop {
                    match detail_receiver.try_recv() {
                        Ok(Ok(full_video)) => {
                            if current.borrow().as_ref().map(|v| v.id.as_str()) == Some(full_video.id.as_str()) {
                                let idx = index.get();
                                if let Some(slot) = videos.borrow_mut().get_mut(idx) {
                                    *slot = full_video;
                                }
                                renderer(idx);
                            }
                        }
                        Ok(Err(err)) => {
                            status.set_text(&format!("Falha ao carregar vídeo: {err}"));
                            status.set_visible(true);
                        }
                        Err(mpsc::TryRecvError::Empty) => break,
                        Err(mpsc::TryRecvError::Disconnected) => return glib::ControlFlow::Break,
                    }
                }
                glib::ControlFlow::Continue
            });
        }
        {
            let videos = feed_videos.clone();
            let index = feed_index.clone();
            let renderer = render_video.clone();
            let stack = pages.clone();
            *video_open_ref.borrow_mut() = Some(Rc::new(move |video| {
                *videos.borrow_mut() = vec![video];
                index.set(0);
                stack.set_visible_child_name("Home");
                renderer(0);
            }));
        }
        {
            let videos = feed_videos.clone();
            let index = feed_index.clone();
            let renderer = render_video.clone();
            let cursor = feed_cursor.clone();
            let scope = active_scope.clone();
            let loader = feed_loader.clone();
            next_video.connect_clicked(move |_| {
                let next = index.get().saturating_add(1);
                if next < videos.borrow().len() {
                    index.set(next);
                    renderer(next);
                } else if let Some(cursor) = cursor.borrow().clone() {
                    loader(scope.get(), Some(cursor), true);
                }
            });
        }
        {
            let index = feed_index.clone();
            let renderer = render_video.clone();
            previous_video.connect_clicked(move |_| {
                if index.get() > 0 {
                    let previous = index.get() - 1;
                    index.set(previous);
                    renderer(previous);
                }
            });
        }
        {
            let stream_ref = active_stream.clone();
            let play_btn = play_pause.clone();
            let overlay_btn = play_overlay_btn.clone();
            play_pause.connect_clicked(move |_| {
                if let Some(stream) = stream_ref.borrow().as_ref() {
                    if stream.is_playing() {
                        stream.pause();
                        play_btn.set_icon_name("media-playback-start-symbolic");
                        overlay_btn.set_visible(true);
                    } else {
                        stream.play();
                        play_btn.set_icon_name("media-playback-pause-symbolic");
                        overlay_btn.set_visible(false);
                    }
                }
            });
        }
        {
            // Overlay play button (shown when paused) → play
            let stream_ref = active_stream.clone();
            let play_btn = play_pause.clone();
            let overlay_btn = play_overlay_btn.clone();
            play_overlay_btn.connect_clicked(move |_| {
                if let Some(stream) = stream_ref.borrow().as_ref() {
                    stream.play();
                    play_btn.set_icon_name("media-playback-pause-symbolic");
                    overlay_btn.set_visible(false);
                }
            });
        }
        {
            let stream_ref = active_stream.clone();
            let preferences = preferences.clone();
            let mute_btn = mute_video.clone();
            mute_video.connect_clicked(move |_| {
                let new_muted = !preferences.borrow().muted;
                if let Some(stream) = stream_ref.borrow().as_ref() {
                    stream.set_muted(new_muted);
                    if !new_muted { stream.set_volume(1.0); }
                }
                mute_btn.set_icon_name(if new_muted { "audio-volume-muted-symbolic" } else { "audio-volume-high-symbolic" });
                preferences.borrow_mut().muted = new_muted;
                if let Ok(path) = loops_core::preferences_path() {
                    let _ = loops_core::write_json_atomic(path, &*preferences.borrow());
                }
            });
        }

        // ── Download button ───────────────────────────────────────────────
        {
            let active = active_video.clone();
            let status = feed_status.clone();
            let (dl_sender, dl_receiver) = mpsc::channel::<String>();
            {
                let status = status.clone();
                glib::timeout_add_local(Duration::from_millis(200), move || {
                    loop {
                        match dl_receiver.try_recv() {
                            Ok(msg) => { status.set_text(&msg); status.set_visible(true); }
                            Err(mpsc::TryRecvError::Empty) => break,
                            Err(mpsc::TryRecvError::Disconnected) => return glib::ControlFlow::Break,
                        }
                    }
                    glib::ControlFlow::Continue
                });
            }
            download_btn.connect_clicked(move |_| {
                let Some(video) = active.borrow().clone() else { return; };
                let Some(url) = video.video_url.clone() else { return; };
                let vid_id = video.id.clone();
                status.set_text("Baixando vídeo…");
                status.set_visible(true);
                let tx = dl_sender.clone();
                std::thread::spawn(move || {
                    let downloads = std::env::var_os("HOME")
                        .map(std::path::PathBuf::from)
                        .map(|h| h.join("Downloads"))
                        .unwrap_or_else(|| std::path::PathBuf::from("/tmp"));
                    let target = downloads.join(format!("loops_{vid_id}.mp4"));
                    match loops_core::api::cache_media(&url, &format!("dl_{vid_id}")) {
                        Ok(cached) => {
                            let _ = std::fs::copy(&cached, &target);
                            let _ = tx.send(format!("Vídeo salvo em Downloads/loops_{vid_id}.mp4"));
                        }
                        Err(e) => { let _ = tx.send(format!("Falha ao baixar vídeo: {e}")); }
                    }
                });
            });
        }

        // ── Fullscreen button ─────────────────────────────────────────────
        {
            let win = window.clone();
            fullscreen_btn.connect_clicked(move |btn| {
                if win.is_fullscreen() {
                    win.unfullscreen();
                    btn.set_icon_name("view-fullscreen-symbolic");
                } else {
                    win.fullscreen();
                    btn.set_icon_name("view-restore-symbolic");
                }
            });
        }

        // ── Progress scale seek ───────────────────────────────────────────
        {
            let stream_seek = active_stream.clone();
            let is_seeking = Rc::new(Cell::new(false));
            let is_seeking2 = is_seeking.clone();
            progress_scale.connect_change_value(move |_, _, value| {
                is_seeking2.set(true);
                if let Some(stream) = stream_seek.borrow().as_ref() {
                    // value is seconds; GtkMediaStream uses microseconds
                    stream.seek((value * 1_000_000.0) as i64);
                }
                is_seeking2.set(false);
                glib::signal::Propagation::Proceed
            });
            // Progress timer – update every 500 ms
            let stream_tick = active_stream.clone();
            let scale_tick = progress_scale.clone();
            let pos_lbl = lbl_time_pos.clone();
            let dur_lbl = lbl_time_dur.clone();
            let seeking_tick = is_seeking.clone();
            glib::timeout_add_local(Duration::from_millis(500), move || {
                if seeking_tick.get() { return glib::ControlFlow::Continue; }
                if let Some(stream) = stream_tick.borrow().as_ref() {
                    let pos_us = stream.timestamp();
                    let dur_us = stream.duration();
                    let pos_s = (pos_us as f64 / 1_000_000.0).max(0.0);
                    let dur_s = (dur_us as f64 / 1_000_000.0).max(0.0);
                    if dur_s > 0.0 {
                        scale_tick.set_range(0.0, dur_s);
                        scale_tick.set_value(pos_s);
                    }
                    let fmt = |s: f64| -> String {
                        let secs = s as u64;
                        format!("{}:{:02}", secs / 60, secs % 60)
                    };
                    pos_lbl.set_text(&fmt(pos_s));
                    dur_lbl.set_text(&fmt(dur_s));
                }
                glib::ControlFlow::Continue
            });
        }

        // ── Scroll gesture on video_frame → switch videos ─────────────────
        {
            let videos = feed_videos.clone();
            let index = feed_index.clone();
            let renderer = render_video.clone();
            let cursor = feed_cursor.clone();
            let scope = active_scope.clone();
            let loader = feed_loader.clone();
            let last_scroll = Rc::new(Cell::new(std::time::Instant::now()));
            let wheel = gtk::EventControllerScroll::new(
                gtk::EventControllerScrollFlags::VERTICAL
            );
            wheel.connect_scroll(move |_, _dx, dy| {
                let now = std::time::Instant::now();
                if now.duration_since(last_scroll.get()).as_millis() < 350 {
                    return glib::signal::Propagation::Proceed;
                }
                last_scroll.set(now);
                if dy > 0.25 {
                    let next = index.get().saturating_add(1);
                    if next < videos.borrow().len() {
                        index.set(next);
                        renderer(next);
                    } else if let Some(c) = cursor.borrow().clone() {
                        loader(scope.get(), Some(c), true);
                    }
                } else if dy < -0.25 && index.get() > 0 {
                    let prev = index.get() - 1;
                    index.set(prev);
                    renderer(prev);
                }
                glib::signal::Propagation::Stop
            });
            video_frame.add_controller(wheel);
        }

        // ── Click on video frame → toggle play/pause ───────────────────────
        {
            let stream_ref = active_stream.clone();
            let play_btn = play_pause.clone();
            let overlay_btn = play_overlay_btn.clone();
            let click = gtk::GestureClick::new();
            click.connect_released(move |_, _, _, _| {
                if let Some(stream) = stream_ref.borrow().as_ref() {
                    if stream.is_playing() {
                        stream.pause();
                        play_btn.set_icon_name("media-playback-start-symbolic");
                        overlay_btn.set_visible(true);
                    } else {
                        stream.play();
                        play_btn.set_icon_name("media-playback-pause-symbolic");
                        overlay_btn.set_visible(false);
                    }
                }
            });
            video_frame.add_controller(click);
        }

        // ── Keyboard shortcuts ─────────────────────────────────────────────
        {
            let stream_key = active_stream.clone();
            let play_btn_key = play_pause.clone();
            let overlay_btn_key = play_overlay_btn.clone();
            let mute_btn_key = mute_video.clone();
            let prefs_key = preferences.clone();
            let win_key = window.clone();
            let full_btn_key = fullscreen_btn.clone();
            let videos_key = feed_videos.clone();
            let index_key = feed_index.clone();
            let renderer_key = render_video.clone();
            let cursor_key = feed_cursor.clone();
            let scope_key = active_scope.clone();
            let loader_key = feed_loader.clone();
            let key_ctrl = gtk::EventControllerKey::new();
            key_ctrl.connect_key_pressed(move |_, keyval, _, _| {
                match keyval {
                    gdk::Key::space => {
                        if let Some(stream) = stream_key.borrow().as_ref() {
                            if stream.is_playing() {
                                stream.pause();
                                play_btn_key.set_icon_name("media-playback-start-symbolic");
                                overlay_btn_key.set_visible(true);
                            } else {
                                stream.play();
                                play_btn_key.set_icon_name("media-playback-pause-symbolic");
                                overlay_btn_key.set_visible(false);
                            }
                        }
                        glib::signal::Propagation::Stop
                    }
                    gdk::Key::Down | gdk::Key::Page_Down => {
                        let next = index_key.get().saturating_add(1);
                        if next < videos_key.borrow().len() {
                            index_key.set(next);
                            renderer_key(next);
                        } else if let Some(c) = cursor_key.borrow().clone() {
                            loader_key(scope_key.get(), Some(c), true);
                        }
                        glib::signal::Propagation::Stop
                    }
                    gdk::Key::Up | gdk::Key::Page_Up => {
                        if index_key.get() > 0 {
                            let prev = index_key.get() - 1;
                            index_key.set(prev);
                            renderer_key(prev);
                        }
                        glib::signal::Propagation::Stop
                    }
                    gdk::Key::m | gdk::Key::M => {
                        let new_muted = !prefs_key.borrow().muted;
                        if let Some(stream) = stream_key.borrow().as_ref() {
                            stream.set_muted(new_muted);
                            if !new_muted { stream.set_volume(1.0); }
                        }
                        mute_btn_key.set_icon_name(if new_muted { "audio-volume-muted-symbolic" } else { "audio-volume-high-symbolic" });
                        prefs_key.borrow_mut().muted = new_muted;
                        if let Ok(path) = loops_core::preferences_path() {
                            let _ = loops_core::write_json_atomic(path, &*prefs_key.borrow());
                        }
                        glib::signal::Propagation::Stop
                    }
                    gdk::Key::f | gdk::Key::F => {
                        if win_key.is_fullscreen() {
                            win_key.unfullscreen();
                            full_btn_key.set_icon_name("view-fullscreen-symbolic");
                        } else {
                            win_key.fullscreen();
                            full_btn_key.set_icon_name("view-restore-symbolic");
                        }
                        glib::signal::Propagation::Stop
                    }
                    _ => glib::signal::Propagation::Proceed,
                }
            });
            window.add_controller(key_ctrl);
        }

        let status_for_poll = feed_status.clone();
        let videos_for_poll = feed_videos.clone();
        let index_for_poll = feed_index.clone();
        let renderer_for_poll = render_video.clone();
        let active_for_poll = active_scope.clone();
        let request_id_for_poll = request_id.clone();
        let cursor_for_poll = feed_cursor.clone();
        let loading_for_poll = loading_feed.clone();
        glib::timeout_add_local(Duration::from_millis(100), move || {
            loop {
                match feed_receiver.try_recv() {
                    Ok(event) if event.scope == active_for_poll.get()
                        && event.request_id == request_id_for_poll.get() => {
                            loading_for_poll.set(false);
                            match event.result {
                                Ok(page) if page.videos.is_empty() && !event.append => {
                                    videos_for_poll.borrow_mut().clear();
                                    *cursor_for_poll.borrow_mut() = page.next_cursor;
                                    status_for_poll.set_text("Nenhum vídeo encontrado.");
                                    status_for_poll.set_visible(true);
                                }
                                Ok(page) => {
                                    *cursor_for_poll.borrow_mut() = page.next_cursor;
                                    let first_index = if event.append {
                                        let mut videos = videos_for_poll.borrow_mut();
                                        let first = videos.len();
                                        videos.extend(page.videos);
                                        first
                                    } else {
                                        *videos_for_poll.borrow_mut() = page.videos;
                                        0
                                    };
                                    index_for_poll.set(first_index);
                                    if videos_for_poll.borrow().is_empty() {
                                        status_for_poll.set_text("Nenhum vídeo encontrado.");
                                        status_for_poll.set_visible(true);
                                    } else {
                                        renderer_for_poll(first_index);
                                    }
                                }
                                Err(error) => {
                                    status_for_poll.set_text(&format!("Erro ao carregar o feed: {error}"));
                                    status_for_poll.set_visible(true);
                                }
                            }
                        }
                    Ok(_) => continue,
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => return glib::ControlFlow::Break,
                }
            }
            glib::ControlFlow::Continue
        });
        let comment_box_for_poll = comments_box.clone();
        let comment_status_for_poll = comment_status.clone();
        let active_video_for_poll = active_video.clone();
        let entry_for_poll = comment_entry.clone();
        let post_button_for_poll = post_comment_button.clone();
        let session_for_comments = session.clone();
        let sender_for_comments = comment_sender.clone();
        let profile_loader_for_comments = profile_loader_ref.clone();
        let pages_for_comments = pages.clone();
        let translation_preferences = preferences.clone();
        let translation_widgets = Rc::new(RefCell::new(HashMap::<String, (gtk::Button, gtk::Label)>::new()));
        let translation_cache = Rc::new(RefCell::new(HashMap::<String, String>::new()));
        let translation_widgets_for_poll = translation_widgets.clone();
        let translation_cache_for_poll = translation_cache.clone();
        glib::timeout_add_local(Duration::from_millis(100), move || {
            loop {
                match comment_receiver.try_recv() {
                    Ok(CommentEvent::CommentsLoaded(video_id, result)) => {
                        if active_video_for_poll.borrow().as_ref().map(|video| video.id.as_str()) != Some(video_id.as_str()) {
                            continue;
                        }
                        let mut child = comment_box_for_poll.first_child();
                        while let Some(row) = child {
                            child = row.next_sibling();
                            comment_box_for_poll.remove(&row);
                        }
                        translation_widgets_for_poll.borrow_mut().clear();
                        match result {
                            Ok(comments) if comments.is_empty() => {
                                comment_status_for_poll.set_text("Nenhum comentário ainda. Seja o primeiro!");
                            }
                            Ok(comments) => {
                                comment_status_for_poll.set_text("");
                                for comment in comments {
                                    let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
                                    row.add_css_class("comment-card");
                                    let author_account = comment.account.clone();
                                    let author = author_account.as_ref()
                                        .map(|account| if account.display_name.is_empty() { account.username.as_str() } else { account.display_name.as_str() })
                                        .filter(|value| !value.is_empty()).unwrap_or("Usuário");
                                    let loader = profile_loader_for_comments.clone();
                                    let author_id = author_account.as_ref().map(|account| account.id.clone());

                                    // ── Left: Avatar button (42px circle) ──────────────────
                                    let avatar_btn = gtk::Button::new();
                                    avatar_btn.add_css_class("flat");
                                    avatar_btn.add_css_class("comment-avatar-btn");
                                    avatar_btn.set_size_request(42, 42);
                                    avatar_btn.set_halign(gtk::Align::Start);
                                    avatar_btn.set_valign(gtk::Align::Start);
                                    let avatar_w = make_avatar(author_account.as_ref().and_then(|a| a.avatar.as_deref()), 42);
                                    avatar_btn.set_child(Some(&avatar_w));
                                    if let Some(id) = author_id.clone() {
                                        let l = loader.clone();
                                        let pages_ref = pages_for_comments.clone();
                                        avatar_btn.connect_clicked(move |_| {
                                            if let Some(load) = l.borrow().as_ref() {
                                                load(Some(id.clone()));
                                            }
                                            pages_ref.set_visible_child_name("Profile");
                                        });
                                    }
                                    row.append(&avatar_btn);

                                    // ── Center: Details box (Name, Content, Translation, Media) ──
                                    let details_box = gtk::Box::new(gtk::Orientation::Vertical, 2);
                                    details_box.set_hexpand(true);

                                    let author_label = gtk::Button::with_label(author);
                                    author_label.set_halign(gtk::Align::Start);
                                    author_label.add_css_class("flat");
                                    author_label.add_css_class("comment-author-btn");
                                    if let Some(id) = author_id {
                                        let l = loader.clone();
                                        let pages_ref = pages_for_comments.clone();
                                        author_label.connect_clicked(move |_| {
                                            if let Some(load) = l.borrow().as_ref() {
                                                load(Some(id.clone()));
                                            }
                                            pages_ref.set_visible_child_name("Profile");
                                        });
                                    }
                                    details_box.append(&author_label);

                                    if !comment.content.is_empty() {
                                        let content = gtk::Label::new(Some(&comment.content));
                                        content.set_wrap(true);
                                        content.set_halign(gtk::Align::Start);
                                        content.set_selectable(true);
                                        content.add_css_class("comment-text");
                                        details_box.append(&content);

                                        let translate = gtk::Button::with_label("Traduzir");
                                        translate.set_halign(gtk::Align::Start);
                                        translate.add_css_class("flat");
                                        let translation = gtk::Label::new(None);
                                        translation.set_wrap(true);
                                        translation.set_halign(gtk::Align::Start);
                                        translation.set_selectable(true);
                                        translation.add_css_class("comment-translation");
                                        translation.set_visible(false);
                                        translation_widgets_for_poll.borrow_mut().insert(comment.id.clone(), (translate.clone(), translation.clone()));
                                        let translation_id = comment.id.clone();
                                        let target_language = translation_preferences.clone();
                                        let sender = sender_for_comments.clone();
                                        let cache = translation_cache_for_poll.clone();
                                        let source_text = comment.content.clone();
                                        let translation_result = translation.clone();
                                        translate.connect_clicked(move |button| {
                                            if translation_result.is_visible() {
                                                translation_result.set_visible(false);
                                                button.set_label("Traduzir");
                                                return;
                                            }
                                            let target = target_language.borrow().translation_language.clone();
                                            let cache_key = format!("{translation_id}:{target}");
                                            if let Some(cached) = cache.borrow().get(&cache_key).cloned() {
                                                let escaped = glib::markup_escape_text(&cached);
                                                translation_result.set_markup(&format!("<b>{escaped}</b>"));
                                                translation_result.set_visible(true);
                                                button.set_label("Ocultar tradução");
                                                return;
                                            }
                                            button.set_sensitive(false);
                                            button.set_label("Traduzindo…");
                                            let sender = sender.clone();
                                            let id = translation_id.clone();
                                            let text = source_text.clone();
                                            std::thread::spawn(move || {
                                                let result = loops_core::translation::translate_comment(&text, &target);
                                                let _ = sender.send(CommentEvent::TranslationFinished(id, target, result));
                                            });
                                        });
                                        details_box.append(&translate);
                                        details_box.append(&translation);
                                    }

                                    if let Some(media) = comment.media.as_ref() {
                                        let mut urls = Vec::new();
                                        collect_comment_media_urls(media, &mut urls);
                                        if let Some((url, _mime)) = urls.iter().find(|(url,mime)| mime.starts_with("video/") || url.to_ascii_lowercase().split('?').next().unwrap_or("").ends_with(".gif") || url.to_ascii_lowercase().split('?').next().unwrap_or("").ends_with(".webm") || url.to_ascii_lowercase().split('?').next().unwrap_or("").ends_with(".mp4")) {
                                            let animated = gtk::Picture::new();
                                            animated.set_size_request(160,160);
                                            animated.set_can_shrink(true);
                                            animated.set_keep_aspect_ratio(true);
                                            let a = animated.clone();
                                            let gif_url = url.clone();
                                            let c_id = comment.id.clone();
                                            load_media_async(gif_url, format!("c_media_{c_id}"), move |local_path| {
                                                let media_file = gtk::MediaFile::for_file(&gio::File::for_path(&local_path));
                                                media_file.set_loop(true);
                                                media_file.set_muted(true);
                                                media_file.play();
                                                a.set_paintable(Some(&media_file));
                                            });
                                            animated.set_margin_top(4);
                                            details_box.append(&animated);
                                        }
                                    }
                                    row.append(&details_box);

                                    // ── Right: Like button ────────────────────────────────
                                    let count = comment.likes_count;
                                    let initial_like_label = if comment.liked { format!("♥ {count}") } else if count > 0 { format!("♡ {count}") } else { "♡".to_owned() };
                                    let like = gtk::Button::with_label(&initial_like_label);
                                    like.add_css_class("flat");
                                    like.add_css_class("comment-like-btn");
                                    like.set_valign(gtk::Align::Center);
                                    if comment.liked { like.add_css_class("liked"); }
                                    let liked_state = Rc::new(Cell::new(comment.liked));
                                    let count_state = Rc::new(Cell::new(comment.likes_count));
                                    let comment_id_for_like = comment.id.clone();
                                    let session = session_for_comments.clone();
                                    let sender = sender_for_comments.clone();
                                    let video_id_for_like = video_id.clone();
                                    like.connect_clicked(move |button| {
                                        let liked = !liked_state.get();
                                        liked_state.set(liked);
                                        let new_count = if liked {
                                            count_state.get().saturating_add(1)
                                        } else {
                                            count_state.get().saturating_sub(1)
                                        };
                                        count_state.set(new_count);
                                        let label = if liked { format!("♥ {new_count}") } else if new_count > 0 { format!("♡ {new_count}") } else { "♡".to_owned() };
                                        button.set_label(&label);
                                        if liked { button.add_css_class("liked"); } else { button.remove_css_class("liked"); }
                                        if let Some(session) = session.borrow().clone() {
                                            let sender = sender.clone();
                                            let video_id = video_id_for_like.clone();
                                            let comment_id = comment_id_for_like.clone();
                                            std::thread::spawn(move || {
                                                if let Err(error) = loops_core::api::set_comment_liked(&session, &video_id, &comment_id, liked) {
                                                    let _ = sender.send(CommentEvent::ActionStatus(error));
                                                }
                                            });
                                        }
                                    });
                                    row.append(&like);

                                    comment_box_for_poll.append(&row);
                                }
                            }
                            Err(error) => comment_status_for_poll.set_text(&format!("Não foi possível carregar comentários: {error}")),
                        }
                    }
                    Ok(CommentEvent::PostFinished(Ok(()))) => {
                        entry_for_poll.set_sensitive(true);
                        post_button_for_poll.set_sensitive(true);
                        comment_status_for_poll.set_text("");
                    }
                    Ok(CommentEvent::PostFinished(Err(error))) => {
                        entry_for_poll.set_sensitive(true);
                        post_button_for_poll.set_sensitive(true);
                        comment_status_for_poll.set_text(&error);
                    }
                    Ok(CommentEvent::ActionStatus(error)) => comment_status_for_poll.set_text(&error),
                    Ok(CommentEvent::TranslationFinished(comment_id, target, result)) => {
                        if let Some((button, label)) = translation_widgets_for_poll.borrow().get(&comment_id) {
                            button.set_sensitive(true);
                            match result {
                                Ok(result) => {
                                    let translated = result.translated_text.unwrap_or_else(|| format!("O comentário já está em {}.", result.source_language));
                                    translation_cache_for_poll.borrow_mut().insert(format!("{comment_id}:{target}"), translated.clone());
                                    let escaped = glib::markup_escape_text(&translated);
                                    label.set_markup(&format!("<b>{escaped}</b>"));
                                    label.set_visible(true);
                                    button.set_label("Ocultar tradução");
                                }
                                Err(error) => {
                                    label.set_text(&error);
                                    label.set_visible(true);
                                    button.set_label("Fechar aviso");
                                }
                            }
                        }
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => return glib::ControlFlow::Break,
                }
            }
            glib::ControlFlow::Continue
        });
        for (tab, scope) in feed_tabs {
            let loader = feed_loader.clone();
            let tabs = header_tabs.clone();
            let active_button = tab.clone();
            tab.connect_clicked(move |_| {
                let mut child = tabs.first_child();
                while let Some(widget) = child {
                    widget.remove_css_class("active");
                    child = widget.next_sibling();
                }
                active_button.add_css_class("active");
                loader(scope, None, false);
            });
        }

        let notifications_page = gtk::Box::new(gtk::Orientation::Vertical, 12);
        notifications_page.set_margin_top(20);
        notifications_page.set_margin_start(24);
        notifications_page.set_margin_end(24);
        notifications_page.set_vexpand(true);

        let notif_header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let notif_title = gtk::Label::new(Some("Notificações"));
        notif_title.add_css_class("title-2");
        notif_header.append(&notif_title);
        notifications_page.append(&notif_header);

        let top_row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let notification_tabs = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        top_row.append(&notification_tabs);

        let mark_read_button = gtk::Button::with_label("Marcar tudo como lido");
        mark_read_button.add_css_class("notification-mark-read");
        mark_read_button.set_halign(gtk::Align::End);
        mark_read_button.set_hexpand(true);
        top_row.append(&mark_read_button);
        notifications_page.append(&top_row);

        let notification_status = gtk::Label::new(None);
        notification_status.set_halign(gtk::Align::Start);
        notification_status.add_css_class("dim-label");
        notifications_page.append(&notification_status);

        let notification_stack = gtk::Stack::new();
        notification_stack.set_vexpand(true);
        let notification_views = Rc::new(RefCell::new(Vec::<(String, gtk::Box)>::new()));
        let notification_current = Rc::new(RefCell::new("videoLike".to_owned()));
        let notification_specs = [
            ("Curtidas", "videoLike"),
            ("Quem me seguiu", "followers"),
            ("Comentários", "comments"),
            ("Sistema", "system"),
        ];
        let mut notification_buttons = Vec::new();
        for (i, (label, kind)) in notification_specs.into_iter().enumerate() {
            let tab = gtk::Button::with_label(label);
            tab.add_css_class("tag-pill");
            if i == 0 {
                tab.add_css_class("active");
            }
            notification_tabs.append(&tab);
            notification_buttons.push((tab, kind.to_owned()));
            let scroll = gtk::ScrolledWindow::new();
            scroll.set_vexpand(true);
            let rows = gtk::Box::new(gtk::Orientation::Vertical, 8);
            scroll.set_child(Some(&rows));
            notification_stack.add_named(&scroll, Some(kind));
            notification_views.borrow_mut().push((kind.to_owned(), rows));
        }
        notifications_page.append(&notification_stack);
        pages.add_named(&notifications_page, Some("Notifications"));
        let (notification_sender, notification_receiver) = mpsc::channel::<NotificationEvent>();
        for (tab, kind) in &notification_buttons {
            let current = notification_current.clone();
            let stack = notification_stack.clone();
            let status = notification_status.clone();
            let session = session.clone();
            let sender = notification_sender.clone();
            let peers = notification_buttons.clone();
            let k = kind.clone();
            tab.connect_clicked(move |_| {
                for (other_tab, other_k) in &peers {
                    if other_k == &k {
                        other_tab.add_css_class("active");
                    } else {
                        other_tab.remove_css_class("active");
                    }
                }
                *current.borrow_mut() = k.clone();
                stack.set_visible_child_name(&k);
                status.set_text("Carregando notificações…");
                let Some(session) = session.borrow().clone() else {
                    status.set_text("Entre para ver suas notificações.");
                    return;
                };
                let sender = sender.clone();
                let k_clone = k.clone();
                std::thread::spawn(move || {
                    let _ = sender.send(NotificationEvent::Loaded(k_clone.clone(), loops_core::api::fetch_notifications(&session, &k_clone)));
                });
            });
        }
        {
            let current = notification_current.clone();
            let session = session.clone();
            let sender = notification_sender.clone();
            let status = notification_status.clone();
            mark_read_button.connect_clicked(move |_| {
                let Some(session) = session.borrow().clone() else { status.set_text("Entre para continuar."); return; };
                let kind = current.borrow().clone();
                status.set_text("Marcando notificações como lidas…");
                let sender = sender.clone();
                std::thread::spawn(move || {
                    let result = loops_core::api::mark_notifications_read(&session, &kind);
                    let _ = sender.send(NotificationEvent::Marked(kind, result));
                });
            });
        }
        {
            let status = notification_status.clone();
            let views = notification_views.clone();
            let current = notification_current.clone();
            let session = session.clone();
            let sender = notification_sender.clone();
            let profile_loader = profile_loader_ref.clone();
            let pages_notif = pages.clone();
            glib::timeout_add_local(Duration::from_millis(100), move || {
                loop {
                    match notification_receiver.try_recv() {
                        Ok(NotificationEvent::Loaded(kind, result)) => {
                            if *current.borrow() != kind { continue; }
                            let mut views = views.borrow_mut();
                            let Some((_, rows)) = views.iter_mut().find(|(view_kind, _)| *view_kind == kind) else { continue; };
                            let mut child = rows.first_child();
                            while let Some(row) = child { child = row.next_sibling(); rows.remove(&row); }
                            match result {
                                Ok(items) if items.is_empty() => status.set_text("Nenhuma notificação por aqui ainda."),
                                Ok(items) => {
                                    let unread = items.iter().filter(|item| !item.read).count();
                                    status.set_text(&format!("{} notificações · {unread} não lidas", items.len()));
                                    for item in items {
                                        let card = gtk::Box::new(gtk::Orientation::Horizontal, 12);
                                        card.set_margin_start(12);
                                        card.set_margin_end(12);
                                        card.set_margin_top(8);
                                        card.set_margin_bottom(8);
                                        card.add_css_class("comment-card");

                                        if !item.read {
                                            let unread_dot = gtk::Label::new(Some("●"));
                                            unread_dot.add_css_class("notification-unread-dot");
                                            card.append(&unread_dot);
                                        }

                                        let is_system = kind == "system";
                                        let actor_account = item.account.clone();
                                        if !is_system {
                                            let avatar = make_avatar(actor_account.as_ref().and_then(|a| a.avatar.as_deref()), 42);
                                            card.append(&avatar);
                                        }

                                        let text_box = gtk::Box::new(gtk::Orientation::Vertical, 3);
                                        text_box.set_hexpand(true);

                                        let (uname, _display) = if let Some(ref acc) = actor_account {
                                            let u = if acc.username.is_empty() { "Alguém" } else { &acc.username };
                                            (format!("@{u}"), acc.display_name.clone())
                                        } else {
                                            ("Loops".to_string(), "Loops".to_string())
                                        };

                                        let actor_btn = gtk::Button::with_label(&uname);
                                        actor_btn.set_halign(gtk::Align::Start);
                                        actor_btn.add_css_class("flat");
                                        actor_btn.add_css_class("heading");
                                        if let Some(ref acc) = actor_account {
                                            let aid = acc.id.clone();
                                            let loader = profile_loader.clone();
                                            let p_ref = pages_notif.clone();
                                            actor_btn.connect_clicked(move |_| {
                                                if let Some(load) = loader.borrow().as_ref() {
                                                    load(Some(aid.clone()));
                                                }
                                                p_ref.set_visible_child_name("Profile");
                                            });
                                        }
                                        text_box.append(&actor_btn);

                                        let msg_label = gtk::Label::new(Some(&item.summary));
                                        msg_label.set_halign(gtk::Align::Start);
                                        msg_label.set_wrap(true);
                                        text_box.append(&msg_label);

                                        if let Some(created_at) = item.created_at {
                                            let date_str = created_at.replace("T", " ");
                                            let display_date = if date_str.len() > 16 { &date_str[..16] } else { &date_str };
                                            let date = gtk::Label::new(Some(display_date));
                                            date.set_halign(gtk::Align::Start);
                                            date.add_css_class("dim-label");
                                            text_box.append(&date);
                                        }

                                        card.append(&text_box);
                                        rows.append(&card);
                                    }
                                }
                                Err(error) => status.set_text(&format!("Falha ao carregar notificações: {error}")),
                            }
                        }
                        Ok(NotificationEvent::Marked(kind, Ok(()))) => {
                            status.set_text("Notificações marcadas como lidas.");
                            if let Some(session) = session.borrow().clone() {
                                let sender = sender.clone();
                                std::thread::spawn(move || {
                                    let result = loops_core::api::fetch_notifications(&session, &kind);
                                    let _ = sender.send(NotificationEvent::Loaded(kind, result));
                                });
                            }
                        }
                        Ok(NotificationEvent::Marked(_, Err(error))) => status.set_text(&format!("Falha ao marcar como lidas: {error}")),
                        Err(mpsc::TryRecvError::Empty) => break,
                        Err(mpsc::TryRecvError::Disconnected) => return glib::ControlFlow::Break,
                    }
                }
                glib::ControlFlow::Continue
            });
        }
        let settings_scroll = gtk::ScrolledWindow::new();
        settings_scroll.set_vexpand(true);
        settings_scroll.set_hexpand(true);
        let settings_page = gtk::Box::new(gtk::Orientation::Vertical, 14);
        settings_page.set_margin_top(28);
        settings_page.set_margin_bottom(28);
        settings_page.set_margin_start(32);
        settings_page.set_margin_end(32);
        settings_scroll.set_child(Some(&settings_page));

        let settings_title = gtk::Label::new(Some("Configurações"));
        settings_title.add_css_class("title-2");
        settings_title.set_halign(gtk::Align::Start);
        settings_page.append(&settings_title);

        let appearance_lbl = gtk::Label::new(Some("Aparência"));
        appearance_lbl.add_css_class("heading");
        appearance_lbl.set_halign(gtk::Align::Start);
        settings_page.append(&appearance_lbl);
        let theme_picker = gtk::DropDown::from_strings(&["Sistema", "Claro", "Escuro"]);
        let theme_index = match preferences.borrow().theme.as_str() { "light" => 1, "dark" => 2, _ => 0 };
        theme_picker.set_selected(theme_index);
        settings_page.append(&theme_picker);

        let trans_title = gtk::Label::new(Some("Gerenciador de tradução local (Argos)"));
        trans_title.add_css_class("heading");
        trans_title.set_halign(gtk::Align::Start);
        trans_title.set_margin_top(8);
        settings_page.append(&trans_title);

        let trans_desc = gtk::Label::new(Some(
            "Traduz comentários offline no seu dispositivo. Escolha o idioma de destino e gerencie os pacotes de modelos baixados."
        ));
        trans_desc.set_wrap(true);
        trans_desc.set_halign(gtk::Align::Start);
        trans_desc.add_css_class("dim-label");
        settings_page.append(&trans_desc);

        let lang_options: Vec<(&str, &str)> = vec![
            ("pt", "Português (pt)"),
            ("en", "English (en)"),
            ("es", "Español (es)"),
            ("fr", "Français (fr)"),
            ("de", "Deutsch (de)"),
            ("it", "Italiano (it)"),
            ("ja", "日本語 (ja)"),
            ("ko", "한국어 (ko)"),
            ("ru", "Русский (ru)"),
            ("zh", "中文 (zh)"),
        ];
        let lang_labels: Vec<&str> = lang_options.iter().map(|(_, l)| *l).collect();
        let lang_picker = gtk::DropDown::from_strings(&lang_labels);
        let current_lang = preferences.borrow().translation_language.clone();
        let lang_idx = lang_options.iter().position(|(c, _)| *c == current_lang).unwrap_or(0) as u32;
        lang_picker.set_selected(lang_idx);
        let lang_row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let lang_lbl = gtk::Label::new(Some("Traduzir comentários para"));
        lang_lbl.set_halign(gtk::Align::Start);
        lang_lbl.set_hexpand(true);
        lang_row.append(&lang_lbl);
        lang_row.append(&lang_picker);
        settings_page.append(&lang_row);

        let install_pair_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let pair_options: Vec<(&str, &str, &str)> = vec![
            ("en", "pt", "Inglês → Português (en → pt)"),
            ("pt", "en", "Português → Inglês (pt → en)"),
            ("es", "en", "Espanhol → Inglês (es → en)"),
            ("en", "es", "Inglês → Espanhol (en → es)"),
            ("fr", "en", "Francês → Inglês (fr → en)"),
            ("de", "en", "Alemão → Inglês (de → en)"),
            ("it", "en", "Italiano → Inglês (it → en)"),
            ("ja", "en", "Japonês → Inglês (ja → en)"),
            ("ko", "en", "Coreano → Inglês (ko → en)"),
            ("ru", "en", "Russo → Inglês (ru → en)"),
            ("zh", "en", "Chinês → Inglês (zh → en)"),
        ];
        let pair_labels: Vec<&str> = pair_options.iter().map(|(_, _, l)| *l).collect();
        let pair_picker = gtk::DropDown::from_strings(&pair_labels);
        pair_picker.set_hexpand(true);
        let install_model_btn = gtk::Button::with_label("Baixar modelo");
        install_model_btn.add_css_class("suggested-action");
        let refresh_models_btn = gtk::Button::with_label("Atualizar");
        install_pair_row.append(&pair_picker);
        install_pair_row.append(&install_model_btn);
        install_pair_row.append(&refresh_models_btn);
        settings_page.append(&install_pair_row);

        let trans_mgr_status = gtk::Label::new(Some("Modelos instalados localmente:"));
        trans_mgr_status.add_css_class("dim-label");
        trans_mgr_status.set_halign(gtk::Align::Start);
        settings_page.append(&trans_mgr_status);

        let installed_models_box = gtk::Box::new(gtk::Orientation::Vertical, 6);
        settings_page.append(&installed_models_box);

        let settings_actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        settings_actions.set_margin_top(8);
        let edit_profile_button = gtk::Button::with_label("Editar perfil…");
        let privacy_button = gtk::Button::with_label("Privacidade…");
        settings_actions.append(&edit_profile_button);
        settings_actions.append(&privacy_button);
        settings_page.append(&settings_actions);
        let preferences_status = gtk::Label::new(Some("As preferências são salvas neste dispositivo."));
        preferences_status.add_css_class("dim-label");
        preferences_status.set_halign(gtk::Align::Start);
        settings_page.append(&preferences_status);
        pages.add_named(&settings_scroll, Some("Settings"));
        {
            let parent = window.clone(); let session = session.clone();
            edit_profile_button.connect_clicked(move |_| {
                let Some(current_session) = session.borrow().clone() else { return; };
                let account = current_session.account.clone().unwrap_or_default();
                let editor = gtk::Window::builder().transient_for(&parent).modal(true).title("Editar perfil").default_width(480).default_height(500).build();
                let body = gtk::Box::new(gtk::Orientation::Vertical, 10);
                body.set_margin_top(18); body.set_margin_bottom(18); body.set_margin_start(18); body.set_margin_end(18);
                let name = gtk::Entry::new(); name.set_placeholder_text(Some("Nome de exibição")); name.set_max_length(30); name.set_text(&account.display_name);
                let username = gtk::Entry::new(); username.set_editable(false); username.set_text(&account.username);
                let bio = gtk::TextView::new(); bio.set_wrap_mode(gtk::WrapMode::WordChar); bio.set_size_request(-1,130); bio.buffer().set_text(&account.bio);
                let profile_link = gtk::Entry::new(); profile_link.set_placeholder_text(Some("Adicionar link HTTPS ao perfil"));
                let link_button = gtk::Button::with_label("Adicionar link");
                let profile_links = gtk::Box::new(gtk::Orientation::Vertical,4);
                let image_row = gtk::Box::new(gtk::Orientation::Horizontal,8);
                let avatar_button = gtk::Button::with_label("Alterar foto");
                let header_button = gtk::Button::with_label("Alterar capa");
                image_row.append(&avatar_button); image_row.append(&header_button);
                body.append(&gtk::Label::new(Some("Nome"))); body.append(&name);
                body.append(&gtk::Label::new(Some("Nome de usuário (somente leitura)"))); body.append(&username);
                body.append(&gtk::Label::new(Some("Bio"))); body.append(&bio);
                body.append(&profile_link); body.append(&link_button); body.append(&profile_links); body.append(&image_row);
                let status = gtk::Label::new(None); status.set_wrap(true); body.append(&status);
                let save = gtk::Button::with_label("Salvar perfil"); save.add_css_class("suggested-action"); body.append(&save);
                editor.set_child(Some(&body)); editor.present();
                let (sender, receiver) = mpsc::channel::<ProfileEditEvent>();
                if let Some(session_data)=session.borrow().clone(){let sender=sender.clone();std::thread::spawn(move||{let result=loops_core::api::fetch_profile_links(&session_data);let _=sender.send(ProfileEditEvent::LinksLoaded(result));});}
                let name_for_save = name.clone(); let bio_for_save = bio.clone(); let status_for_save = status.clone(); let save_button = save.clone(); let session_for_save = session.clone(); let sender_for_save = sender.clone();
                save.connect_clicked(move |_| {
                    let Some(session_data) = session_for_save.borrow().clone() else { return; };
                    let name_text = name_for_save.text().trim().to_owned();
                    let buffer = bio_for_save.buffer(); let (start,end) = buffer.bounds(); let bio_text = buffer.text(&start,&end,true).to_string();
                    save_button.set_sensitive(false); status_for_save.set_text("Salvando…"); let sender = sender_for_save.clone();
                    std::thread::spawn(move || { let result = loops_core::api::update_profile(&session_data,&name_text,&bio_text); let _ = sender.send(ProfileEditEvent::Saved(result)); });
                });
                {
                    let parent = editor.clone(); let session = session.clone(); let status = status.clone(); let sender = sender.clone();
                    let choose_image = move |field: &'static str| {
                        let chooser = gtk::FileChooserNative::new(Some("Escolher imagem"),Some(&parent),gtk::FileChooserAction::Open,Some("Enviar"),Some("Cancelar"));
                        let filter=gtk::FileFilter::new();filter.set_name(Some("Imagens"));filter.add_mime_type("image/jpeg");filter.add_mime_type("image/png");filter.add_mime_type("image/webp");chooser.add_filter(&filter);
                        let session=session.clone();let status=status.clone();let sender=sender.clone();
                        chooser.connect_response(move |chooser,response| {
                            if response==gtk::ResponseType::Accept {
                                if let Some(path)=chooser.file().and_then(|file|file.path()) {
                                    let Some(session)=session.borrow().clone() else { return; };
                                    status.set_text("Enviando imagem…");let sender=sender.clone();
                                    std::thread::spawn(move || { let result=loops_core::api::upload_profile_image(&session,&path,field);let _=sender.send(ProfileEditEvent::ImageUploaded(result)); });
                                }
                            }
                            chooser.destroy();
                        });chooser.show();
                    };
                    let choose_avatar=choose_image.clone();avatar_button.connect_clicked(move |_|choose_avatar("avatar"));
                    header_button.connect_clicked(move |_|choose_image("header"));
                }
                {
                    let link=profile_link.clone();let session=session.clone();let status=status.clone();let sender=sender.clone();
                    link_button.connect_clicked(move |_| {
                        let url=link.text().trim().to_owned();if url.is_empty(){return;}
                        let Some(session_data)=session.borrow().clone() else{return;};let sender=sender.clone();status.set_text("Adicionando link…");
                        std::thread::spawn(move || {let result=loops_core::api::add_profile_link(&session_data,&url).and_then(|_|loops_core::api::fetch_profile_links(&session_data));let _=sender.send(ProfileEditEvent::LinksLoaded(result));});
                    });
                }
                let session = session.clone(); let status = status.clone(); let editor = editor.clone(); let save = save.clone();let links_rows=profile_links.clone();let link_session=session.clone();let link_sender=sender.clone();
                glib::timeout_add_local(Duration::from_millis(100), move || {
                    match receiver.try_recv() {
                        Ok(ProfileEditEvent::Saved(Ok(account))) => {
                            if let Some(session_data) = session.borrow_mut().as_mut() {
                                let mut account = account; account.id = session_data.account.as_ref().map(|a|a.id.clone()).unwrap_or_default();
                                session_data.account = Some(account);
                                if let Ok(path) = loops_core::session_path() { let _ = loops_core::save_session(path, session_data); }
                            }
                            status.set_text("Perfil salvo."); editor.close(); glib::ControlFlow::Break
                        }
                        Ok(ProfileEditEvent::Saved(Err(error))) => { status.set_text(&format!("Falha ao salvar: {error}")); save.set_sensitive(true); glib::ControlFlow::Continue }
                        Ok(ProfileEditEvent::ImageUploaded(Ok(()))) => { status.set_text("Imagem atualizada."); glib::ControlFlow::Continue }
                        Ok(ProfileEditEvent::ImageUploaded(Err(error))) => { status.set_text(&format!("Falha ao atualizar imagem: {error}")); glib::ControlFlow::Continue }
                        Ok(ProfileEditEvent::LinksLoaded(Ok(links))) => {
                            status.set_text("Links do perfil atualizados.");
                            while let Some(row)=links_rows.first_child(){links_rows.remove(&row);}
                            for (link_id,url) in links {
                                let row=gtk::Box::new(gtk::Orientation::Horizontal,6);let label=gtk::Label::new(Some(&url));label.set_hexpand(true);label.set_halign(gtk::Align::Start);row.append(&label);
                                let remove=gtk::Button::with_label("Remover");let id=link_id.clone();let session=link_session.clone();let sender=link_sender.clone();
                                remove.connect_clicked(move |_|{let Some(session_data)=session.borrow().clone() else{return;};let id=id.clone();let sender=sender.clone();std::thread::spawn(move||{let result=loops_core::api::delete_profile_link(&session_data,&id).and_then(|_|loops_core::api::fetch_profile_links(&session_data));let _=sender.send(ProfileEditEvent::LinksLoaded(result));});});row.append(&remove);links_rows.append(&row);
                            }
                            if links_rows.first_child().is_none(){links_rows.append(&gtk::Label::new(Some("Nenhum link adicionado.")));}
                            glib::ControlFlow::Continue
                        }
                        Ok(ProfileEditEvent::LinksLoaded(Err(error))) => { status.set_text(&format!("Links indisponíveis: {error}")); glib::ControlFlow::Continue }
                        Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
                        Err(mpsc::TryRecvError::Disconnected) => glib::ControlFlow::Break,
                    }
                });
            });
        }
        {
            let parent = window.clone(); let session = session.clone();
            privacy_button.connect_clicked(move |_| {
                let Some(session_data) = session.borrow().clone() else { return; };
                let dialog = gtk::Window::builder().transient_for(&parent).modal(true).title("Privacidade e ajustes").default_width(480).default_height(500).build();
                let body = gtk::Box::new(gtk::Orientation::Vertical, 12); body.set_margin_top(18); body.set_margin_bottom(18); body.set_margin_start(18); body.set_margin_end(18);
                let status = gtk::Label::new(Some("Carregando preferências…")); status.set_wrap(true); status.set_halign(gtk::Align::Start); body.append(&status);
                let options = [("discoverable","Conta sugerida para outras pessoas"),("private_account","Conta privada"),("allow_comments","Permitir comentários"),("allow_messages","Permitir mensagens")];
                let mut switches = Vec::new();
                for (key,label) in options { let row = gtk::Box::new(gtk::Orientation::Horizontal,8); let title = gtk::Label::new(Some(label)); title.set_hexpand(true); title.set_halign(gtk::Align::Start); row.append(&title); let toggle = gtk::Switch::new(); toggle.set_sensitive(false); row.append(&toggle); body.append(&row); switches.push((key.to_owned(),toggle)); }
                body.append(&gtk::Label::new(Some("Quem pode enviar mensagens")));
                let dm_policy = gtk::DropDown::from_strings(&["Carregando…"]); dm_policy.set_sensitive(false); body.append(&dm_policy);
                body.append(&gtk::Label::new(Some("Contas bloqueadas")));
                let blocked_scroll=gtk::ScrolledWindow::new();blocked_scroll.set_vexpand(true);let blocked_rows=gtk::Box::new(gtk::Orientation::Vertical,6);blocked_scroll.set_child(Some(&blocked_rows));body.append(&blocked_scroll);
                dialog.set_child(Some(&body)); dialog.present();
                let (sender, receiver) = mpsc::channel::<PrivacyUiEvent>(); let sender = sender.clone();
                let session_for_load = session_data.clone();
                let sender_for_load=sender.clone();
                std::thread::spawn(move || { let _ = sender_for_load.send(PrivacyUiEvent::Loaded(loops_core::api::fetch_privacy_details(&session_for_load))); });
                let session_for_toggle = session_data.clone(); let status_for_poll = status.clone(); let dialog_for_poll = dialog.clone();let dm_keys=Rc::new(RefCell::new(Vec::<String>::new()));let dm_keys_for_poll=dm_keys.clone();let dm_policy_for_poll=dm_policy.clone();let blocked_rows_for_poll=blocked_rows.clone();let sender_for_poll=sender.clone();
                glib::timeout_add_local(Duration::from_millis(100), move || {
                    match receiver.try_recv() {
                        Ok(PrivacyUiEvent::Loaded(Ok(details))) => {
                            for (key,toggle) in &switches {
                                let alias=match key.as_str(){"private_account"=>"private",_=>key.as_str()};
                                if let Some(value) = details.settings.get(key).or_else(||details.settings.get(alias)).and_then(|value|value.as_bool()) { toggle.set_active(value); }
                                toggle.set_sensitive(true);
                                let key = key.clone(); let session = session_for_toggle.clone();
                                toggle.connect_active_notify(move |switch| {
                                    let session = session.clone(); let key = key.clone(); let value = switch.is_active();
                                    std::thread::spawn(move || { let _ = loops_core::api::save_privacy_value(&session,&key,value); });
                                });
                            }
                            let dm=details.direct_messages;let state=dm.get("state").or_else(||dm.get("status")).or_else(||dm.get("enabled")).map(|v|v.as_str().map(str::to_owned).unwrap_or_else(||v.to_string())).unwrap_or_default();
                            let mut states=Vec::<(String,String)>::new();let mut display=Vec::<String>::new();
                            if let Some(values)=dm.get("options").or_else(||dm.get("allowed_states")){
                                if let Some(object)=values.as_object(){for(key,value)in object{let label=value.as_str().unwrap_or(key).to_owned();states.push((label.clone(),key.clone()));display.push(label);}}
                                else if let Some(array)=values.as_array(){for item in array{if let Some(value)=item.as_str(){states.push((value.to_owned(),value.to_owned()));display.push(value.to_owned());}else if let Some(object)=item.as_object(){let value=object.get("value").or_else(||object.get("state")).or_else(||object.get("name")).and_then(serde_json::Value::as_str).unwrap_or_default().to_owned();let label=object.get("label").or_else(||object.get("name")).and_then(serde_json::Value::as_str).unwrap_or(&value).to_owned();states.push((label.clone(),value));display.push(label);}}}
                            }
                            if display.is_empty(){display.push(if state.is_empty(){"Servidor não informou opções".to_owned()}else{state.clone()});states.push((display[0].clone(),state.clone()));}
                            let refs:Vec<&str>=display.iter().map(String::as_str).collect();let model=gtk::StringList::new(&refs);dm_policy_for_poll.set_model(Some(&model));dm_policy_for_poll.set_sensitive(states.len()>1);
                            let selected=states.iter().position(|(_,value)|value==&state).unwrap_or(0);dm_policy_for_poll.set_selected(selected as u32);*dm_keys_for_poll.borrow_mut()=states.into_iter().map(|(_,value)|value).collect();
                            let dm_keys=dm_keys_for_poll.clone();let session=session_for_toggle.clone();dm_policy_for_poll.connect_selected_notify(move|picker|{let index=picker.selected() as usize;let Some(state)=dm_keys.borrow().get(index).cloned()else{return;};let session=session.clone();std::thread::spawn(move||{let _=loops_core::api::update_dm_policy(&session,&state);});});
                            while let Some(row)=blocked_rows_for_poll.first_child(){blocked_rows_for_poll.remove(&row);}
                            for account in details.blocked{let row=gtk::Box::new(gtk::Orientation::Horizontal,8);let name=gtk::Label::new(Some(&account.username));name.set_hexpand(true);name.set_halign(gtk::Align::Start);row.append(&name);let unblock=gtk::Button::with_label("Desbloquear");let id=account.id.clone();let session=session_for_toggle.clone();let sender=sender_for_poll.clone();unblock.connect_clicked(move|button|{button.set_sensitive(false);let id=id.clone();let session=session.clone();let sender=sender.clone();std::thread::spawn(move||{let result=loops_core::api::unblock_account(&session,&id);let event=match result{Ok(())=>PrivacyUiEvent::Reload(session),Err(error)=>PrivacyUiEvent::Failed(error)};let _=sender.send(event);});});row.append(&unblock);blocked_rows_for_poll.append(&row);}
                            status_for_poll.set_text("Preferências carregadas. Alterações são salvas no servidor.");
                            let close = gtk::Button::with_label("Fechar"); let dialog = dialog_for_poll.clone(); close.connect_clicked(move |_|dialog.close()); body.append(&close);
                            glib::ControlFlow::Continue
                        }
                        Ok(PrivacyUiEvent::Loaded(Err(error))) => { status_for_poll.set_text(&format!("Falha ao carregar: {error}")); glib::ControlFlow::Continue }
                        Ok(PrivacyUiEvent::Reload(session))=>{let sender=sender_for_poll.clone();std::thread::spawn(move||{let _=sender.send(PrivacyUiEvent::Loaded(loops_core::api::fetch_privacy_details(&session)));});glib::ControlFlow::Continue}
                        Ok(PrivacyUiEvent::Failed(error))=>{status_for_poll.set_text(&format!("Falha: {error}"));glib::ControlFlow::Continue},
                        Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
                        Err(mpsc::TryRecvError::Disconnected) => glib::ControlFlow::Break,
                    }
                });
            });
        }
        {
            let preferences = preferences.clone();
            let language_preferences = preferences.clone();
            let status = preferences_status.clone();
            theme_picker.connect_selected_notify(move |picker| {
                let selected = picker.selected();
                let theme_name = match selected { 1 => "light", 2 => "dark", _ => "system" };
                preferences.borrow_mut().theme = theme_name.to_owned();
                if let Some(settings) = gtk::Settings::default() {
                    settings.set_gtk_application_prefer_dark_theme(theme_name == "dark");
                }
                if let Ok(path) = loops_core::preferences_path() {
                    match loops_core::write_json_atomic(path, &*preferences.borrow()) {
                        Ok(()) => status.set_text("Preferência salva."),
                        Err(error) => status.set_text(&format!("Não foi possível salvar: {error}")),
                    }
                }
            });
            let preferences = language_preferences;
            let status = preferences_status.clone();
            let lang_codes: Vec<&'static str> = vec!["pt", "en", "es", "fr", "de", "it", "ja", "ko", "ru", "zh"];
            lang_picker.connect_selected_notify(move |picker| {
                let idx = picker.selected() as usize;
                let code = lang_codes.get(idx).copied().unwrap_or("pt");
                preferences.borrow_mut().translation_language = code.to_owned();
                if let Ok(path) = loops_core::preferences_path() {
                    match loops_core::write_json_atomic(path, &*preferences.borrow()) {
                        Ok(()) => status.set_text(&format!("Idioma de tradução definido para: {code}")),
                        Err(error) => status.set_text(&format!("Não foi possível salvar: {error}")),
                    }
                }
            });
        }
        {
            let models_box = installed_models_box.clone();
            let mgr_status = trans_mgr_status.clone();
            let (mgr_tx, mgr_rx) = mpsc::channel::<Result<String, String>>();
            let reload_models: Rc<dyn Fn()> = {
                let models_box = models_box.clone();
                let mgr_status = mgr_status.clone();
                Rc::new(move || {
                    while let Some(child) = models_box.first_child() {
                        models_box.remove(&child);
                    }
                    match loops_core::translation::list_installed_models() {
                        Ok(models) if models.is_empty() => {
                            let empty = gtk::Label::new(Some("Nenhum modelo baixado ainda. Eles são baixados sob demanda ou pelo botão acima."));
                            empty.add_css_class("dim-label");
                            empty.set_halign(gtk::Align::Start);
                            empty.set_wrap(true);
                            models_box.append(&empty);
                        }
                        Ok(models) => {
                            for model in models {
                                let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
                                row.add_css_class("comment-card");
                                let mb = (model.size_bytes as f64) / (1024.0 * 1024.0);
                                let lbl = gtk::Label::new(Some(&format!("{} → {} ({:.1} MB)", model.from, model.to, mb)));
                                lbl.set_halign(gtk::Align::Start);
                                lbl.set_hexpand(true);
                                let rm_btn = gtk::Button::with_label("Remover");
                                rm_btn.add_css_class("destructive-action");
                                let dir_name = model.dir_name.clone();
                                let st = mgr_status.clone();
                                let parent_row = row.clone();
                                let box_ref = models_box.clone();
                                rm_btn.connect_clicked(move |_| {
                                    match loops_core::translation::remove_installed_model(&dir_name) {
                                        Ok(()) => {
                                            box_ref.remove(&parent_row);
                                            st.set_text("Modelo removido.");
                                        }
                                        Err(e) => st.set_text(&format!("Erro ao remover: {e}")),
                                    }
                                });
                                row.append(&lbl);
                                row.append(&rm_btn);
                                models_box.append(&row);
                            }
                        }
                        Err(e) => mgr_status.set_text(&format!("Erro ao listar modelos: {e}")),
                    }
                })
            };
            reload_models();
            let reload_for_btn = reload_models.clone();
            refresh_models_btn.connect_clicked(move |_| {
                reload_for_btn();
            });
            let pair_codes: Vec<(&'static str, &'static str)> = vec![
                ("en", "pt"), ("pt", "en"), ("es", "en"), ("en", "es"),
                ("fr", "en"), ("de", "en"), ("it", "en"), ("ja", "en"),
                ("ko", "en"), ("ru", "en"), ("zh", "en"),
            ];
            let picker = pair_picker.clone();
            let tx = mgr_tx.clone();
            let st = mgr_status.clone();
            install_model_btn.connect_clicked(move |btn| {
                let idx = picker.selected() as usize;
                let (from, to) = pair_codes.get(idx).copied().unwrap_or(("en", "pt"));
                btn.set_sensitive(false);
                st.set_text(&format!("Baixando modelo {from} → {to}…"));
                let tx = tx.clone();
                std::thread::spawn(move || {
                    let res = loops_core::translation::install_model_pair(from, to)
                        .map(|()| format!("Modelo {from} → {to} instalado!"));
                    let _ = tx.send(res);
                });
            });
            let btn_poll = install_model_btn.clone();
            let st_poll = mgr_status.clone();
            let reload_poll = reload_models.clone();
            glib::timeout_add_local(Duration::from_millis(150), move || {
                loop {
                    match mgr_rx.try_recv() {
                        Ok(Ok(msg)) => {
                            btn_poll.set_sensitive(true);
                            st_poll.set_text(&msg);
                            reload_poll();
                        }
                        Ok(Err(err)) => {
                            btn_poll.set_sensitive(true);
                            st_poll.set_text(&format!("Falha ao baixar: {err}"));
                        }
                        Err(mpsc::TryRecvError::Empty) => break,
                        Err(mpsc::TryRecvError::Disconnected) => return glib::ControlFlow::Break,
                    }
                }
                glib::ControlFlow::Continue
            });
        }
        let profile_scroll = gtk::ScrolledWindow::new();
        profile_scroll.set_vexpand(true);
        profile_scroll.set_hexpand(true);

        let profile_body = gtk::Box::new(gtk::Orientation::Vertical, 0);
        profile_body.set_vexpand(true);
        profile_scroll.set_child(Some(&profile_body));

        let banner_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        banner_box.add_css_class("profile-banner");
        banner_box.set_size_request(-1, 160);
        let banner_pic = gtk::Picture::new();
        banner_pic.set_keep_aspect_ratio(true);
        banner_pic.set_can_shrink(true);
        banner_pic.set_size_request(-1, 160);
        banner_box.append(&banner_pic);
        profile_body.append(&banner_box);

        let header_section = gtk::Box::new(gtk::Orientation::Vertical, 8);
        header_section.add_css_class("profile-header-section");
        header_section.set_halign(gtk::Align::Center);
        header_section.set_margin_top(-48);
        header_section.set_margin_start(24);
        header_section.set_margin_end(24);

        let avatar_ring = gtk::Box::new(gtk::Orientation::Vertical, 0);
        avatar_ring.add_css_class("profile-avatar-ring");
        avatar_ring.set_size_request(96, 96);
        avatar_ring.set_halign(gtk::Align::Center);
        avatar_ring.append(&make_avatar(None, 88));
        header_section.append(&avatar_ring);

        let profile_name = gtk::Label::new(Some("Meu perfil"));
        profile_name.add_css_class("profile-name");
        profile_name.set_halign(gtk::Align::Center);
        profile_name.set_justify(gtk::Justification::Center);
        header_section.append(&profile_name);

        let profile_username = gtk::Label::new(None);
        profile_username.add_css_class("profile-username");
        profile_username.set_halign(gtk::Align::Center);
        profile_username.set_justify(gtk::Justification::Center);
        header_section.append(&profile_username);

        let profile_bio = gtk::Label::new(None);
        profile_bio.add_css_class("profile-bio");
        profile_bio.set_wrap(true);
        profile_bio.set_halign(gtk::Align::Center);
        profile_bio.set_justify(gtk::Justification::Center);
        header_section.append(&profile_bio);

        let profile_website = gtk::Label::new(None);
        profile_website.set_use_markup(true);
        profile_website.set_halign(gtk::Align::Center);
        profile_website.set_visible(false);
        header_section.append(&profile_website);

        let stats_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        stats_row.set_halign(gtk::Align::Center);
        stats_row.set_margin_top(6);
        let lbl_vids_stat = gtk::Label::new(Some("0 vídeos"));
        lbl_vids_stat.add_css_class("stat-pill");
        let lbl_foll_stat = gtk::Label::new(Some("0 seguidores"));
        lbl_foll_stat.add_css_class("stat-pill");
        let lbl_likes_stat = gtk::Label::new(Some("0 curtidas"));
        lbl_likes_stat.add_css_class("stat-pill");
        stats_row.append(&lbl_vids_stat);
        stats_row.append(&lbl_foll_stat);
        stats_row.append(&lbl_likes_stat);
        header_section.append(&stats_row);

        let actions_row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        actions_row.set_halign(gtk::Align::Center);
        actions_row.set_margin_top(8);
        let edit_profile_btn = gtk::Button::with_label("Editar perfil");
        edit_profile_btn.add_css_class("profile-action-btn");
        edit_profile_btn.add_css_class("pill");
        let studio_btn = gtk::Button::with_label("Loops Studio");
        studio_btn.add_css_class("profile-action-btn");
        studio_btn.add_css_class("pill");
        let follow_btn = gtk::Button::with_label("Seguir");
        follow_btn.add_css_class("profile-action-btn");
        follow_btn.add_css_class("suggested-action");
        follow_btn.add_css_class("pill");
        let msg_btn = gtk::Button::with_label("Enviar Mensagem");
        msg_btn.add_css_class("profile-action-btn");
        msg_btn.add_css_class("pill");

        actions_row.append(&edit_profile_btn);
        actions_row.append(&studio_btn);
        actions_row.append(&follow_btn);
        actions_row.append(&msg_btn);
        header_section.append(&actions_row);

        {
            let pages = pages.clone();
            edit_profile_btn.connect_clicked(move |_| {
                pages.set_visible_child_name("Settings");
            });
        }
        {
            let pages = pages.clone();
            let loader = studio_loader_ref.clone();
            studio_btn.connect_clicked(move |_| {
                if let Some(load) = loader.borrow().as_ref() {
                    load();
                }
                pages.set_visible_child_name("Loops Studio");
            });
        }
        {
            let pages = pages.clone();
            msg_btn.connect_clicked(move |_| {
                pages.set_visible_child_name("Messages");
            });
        }

        profile_body.append(&header_section);

        let sep_top = gtk::Separator::new(gtk::Orientation::Horizontal);
        sep_top.set_margin_top(12);
        profile_body.append(&sep_top);

        let profile_tab_bar = gtk::Box::new(gtk::Orientation::Horizontal, 16);
        profile_tab_bar.add_css_class("profile-tab-bar");
        profile_tab_bar.set_halign(gtk::Align::Center);
        profile_body.append(&profile_tab_bar);

        let sep_bottom = gtk::Separator::new(gtk::Orientation::Horizontal);
        profile_body.append(&sep_bottom);

        let profile_status = gtk::Label::new(Some("Carregando perfil e vídeos…"));
        profile_status.set_halign(gtk::Align::Center);
        profile_status.set_margin_top(8);
        profile_status.set_margin_bottom(8);
        profile_body.append(&profile_status);

        let profile_rows = gtk::FlowBox::new();
        profile_rows.set_selection_mode(gtk::SelectionMode::None);
        profile_rows.set_min_children_per_line(4);
        profile_rows.set_max_children_per_line(4);
        profile_rows.set_homogeneous(true);
        profile_rows.set_row_spacing(10);
        profile_rows.set_column_spacing(10);
        profile_rows.set_margin_start(24);
        profile_rows.set_margin_end(24);
        profile_rows.set_margin_bottom(24);
        profile_body.append(&profile_rows);

        pages.add_named(&profile_scroll, Some("Profile"));
        let profile_cache = Rc::new(RefCell::new(None::<loops_core::api::ProfileData>));
        let profile_current = Rc::new(RefCell::new("videos".to_owned()));
        let profile_pagination = Rc::new(RefCell::new(ProfilePagination::default()));
        let profile_load_more_ref = Rc::new(RefCell::new(None::<Rc<dyn Fn()>>));
        let profile_renderer: Rc<dyn Fn()> = {
            let cache = profile_cache.clone();
            let current = profile_current.clone();
            let rows = profile_rows.clone();
            let status = profile_status.clone();
            let feed_videos = feed_videos.clone();
            let feed_index = feed_index.clone();
            let render_video = render_video.clone();
            let pages = pages.clone();
            Rc::new(move || {
                while let Some(row) = rows.first_child() { rows.remove(&row); }
                let Some(data) = cache.borrow().clone() else { return; };
                let cur = current.borrow().clone();
                let items: Vec<loops_core::Video> = match cur.as_str() {
                    "popular" => {
                        let mut v = data.videos.clone();
                        v.sort_by(|a, b| b.likes_count.cmp(&a.likes_count));
                        v
                    }
                    "liked" => data.liked_videos.clone(),
                    "saved" => data.saved_videos.clone(),
                    _ => data.videos.clone(),
                };
                if items.is_empty() { status.set_text("Nenhum vídeo nesta seção."); return; }
                status.set_text(&format!("{} vídeos", items.len()));
                for video in items {
                    let card = create_video_grid_card(&video, &feed_videos, &feed_index, &render_video, &pages);
                    rows.insert(&card, -1);
                }
            })
        };
        let (profile_sender, profile_receiver) = mpsc::channel::<ProfileEvent>();
        let (profile_page_sender, profile_page_receiver) = mpsc::channel::<ProfilePageEvent>();
        {
            let status = profile_status.clone();
            let cache = profile_cache.clone();
            let pagination = profile_pagination.clone();
            let name = profile_name.clone();
            let username = profile_username.clone();
            let bio = profile_bio.clone();
            let website = profile_website.clone();
            let banner = banner_pic.clone();
            let avatar_box = avatar_ring.clone();
            let vids_stat = lbl_vids_stat.clone();
            let foll_stat = lbl_foll_stat.clone();
            let likes_stat = lbl_likes_stat.clone();
            let edit_btn = edit_profile_btn.clone();
            let std_btn = studio_btn.clone();
            let flw_btn = follow_btn.clone();
            let msg_btn_widget = msg_btn.clone();
            let tab_bar = profile_tab_bar.clone();
            let profile_current = profile_current.clone();
            let render = profile_renderer.clone();
            let load_more_ref = profile_load_more_ref.clone();
            let session_for_follow = session.clone();
            glib::timeout_add_local(Duration::from_millis(100), move || {
                loop {
                    match profile_receiver.try_recv() {
                        Ok(ProfileEvent(Ok(data))) => {
                            let display = if data.account.display_name.is_empty() { data.account.username.clone() } else { data.account.display_name.clone() };
                            name.set_text(&display);
                            username.set_text(&format!("@{}", data.account.username));
                            bio.set_text(&data.account.bio);
                            bio.set_visible(!data.account.bio.is_empty());

                            if let Some(site) = data.account.website.as_ref().filter(|s| !s.is_empty()) {
                                website.set_markup(&format!("<a href=\"{site}\">🔗 {site}</a>"));
                                website.set_visible(true);
                            } else {
                                website.set_visible(false);
                            }

                            let display_videos_count = data.account.videos_count.max(data.videos.len() as u64);
                            vids_stat.set_text(&format!("{} vídeos", display_videos_count));
                            foll_stat.set_text(&format!("{} seguidores", data.account.followers_count));
                            likes_stat.set_text(&format!("{} curtidas", data.account.likes_count));

                            banner.set_file(None::<&gio::File>);
                            if let Some(banner_url) = data.account.header.clone().or_else(|| data.account.avatar.clone()) {
                                if !banner_url.is_empty() {
                                    let pic = banner.clone();
                                    let key = format!("banner_{}", data.account.id);
                                    load_image_async(banner_url, key, move |path| {
                                        pic.set_file(Some(&gio::File::for_path(&path)));
                                    });
                                }
                            }
                            while let Some(child) = avatar_box.first_child() {
                                avatar_box.remove(&child);
                            }
                            avatar_box.append(&make_avatar(data.account.avatar.as_deref(), 88));

                            let is_self = pagination.borrow().is_self;
                            edit_btn.set_visible(is_self);
                            std_btn.set_visible(is_self);
                            flw_btn.set_visible(!is_self);
                            msg_btn_widget.set_visible(!is_self);

                            if !is_self {
                                flw_btn.set_label(if data.account.is_following { "✓ Seguindo" } else { "Seguir" });
                                let id = data.account.id.clone();
                                let session = session_for_follow.borrow().clone();
                                flw_btn.connect_clicked(move |btn| {
                                    btn.set_sensitive(false);
                                    btn.set_label("✓ Seguindo");
                                    if let Some(session) = session.clone() {
                                        let id = id.clone();
                                        std::thread::spawn(move || {
                                            let _ = loops_core::api::set_account_following(&session, &id, true);
                                        });
                                    }
                                });
                            }

                            let tab_specs: Vec<(&'static str, &'static str)> = if is_self {
                                vec![("VÍDEOS", "videos"), ("CURTIDAS", "liked"), ("SALVOS", "saved")]
                            } else {
                                vec![("VÍDEOS", "videos"), ("POPULARES", "popular")]
                            };

                            while let Some(child) = tab_bar.first_child() {
                                tab_bar.remove(&child);
                            }
                            let current_tab = profile_current.borrow().clone();
                            let active_key = if tab_specs.iter().any(|(_, k)| *k == current_tab) {
                                current_tab
                            } else {
                                "videos".to_string()
                            };
                            *profile_current.borrow_mut() = active_key.clone();

                            let tab_buttons = Rc::new(RefCell::new(Vec::<(String, gtk::Button)>::new()));
                            for (label, key) in tab_specs {
                                let btn = gtk::Button::with_label(label);
                                btn.add_css_class("profile-tab-btn");
                                if key == active_key {
                                    btn.add_css_class("active");
                                }
                                tab_bar.append(&btn);
                                tab_buttons.borrow_mut().push((key.to_string(), btn.clone()));

                                let key_str = key.to_string();
                                let current = profile_current.clone();
                                let render = render.clone();
                                let load_more = load_more_ref.clone();
                                let all_btns = tab_buttons.clone();
                                btn.connect_clicked(move |_| {
                                    *current.borrow_mut() = key_str.clone();
                                    for (k, b) in all_btns.borrow().iter() {
                                        if k == &key_str {
                                            b.add_css_class("active");
                                        } else {
                                            b.remove_css_class("active");
                                        }
                                    }
                                    render();
                                    if let Some(load) = load_more.borrow().as_ref() {
                                        load();
                                    }
                                });
                            }

                            {
                                let mut state = pagination.borrow_mut();
                                state.cursors.clear();
                                state.cursors.insert("videos".to_owned(), data.videos_cursor.clone());
                                state.cursors.insert("liked".to_owned(), data.liked_cursor.clone());
                                state.cursors.insert("saved".to_owned(), data.saved_cursor.clone());
                                state.loading = false;
                            }
                            *cache.borrow_mut() = Some(data);
                            render();
                        }
                        Ok(ProfileEvent(Err(error))) => status.set_text(&format!("Não foi possível carregar seu perfil: {error}")),
                        Err(mpsc::TryRecvError::Empty) => break,
                        Err(mpsc::TryRecvError::Disconnected) => return glib::ControlFlow::Break,
                    }
                }
                glib::ControlFlow::Continue
            });
        }
        {
            let cache = profile_cache.clone();
            let pagination = profile_pagination.clone();
            let render = profile_renderer.clone();
            let status = profile_status.clone();
            glib::timeout_add_local(Duration::from_millis(100), move || {
                loop {
                    match profile_page_receiver.try_recv() {
                        Ok(ProfilePageEvent { account_id, tab, result }) => {
                            let mut state = pagination.borrow_mut();
                            if state.account_id != account_id { continue; }
                            state.loading = false;
                            match result {
                                Ok(page) => {
                                    if let Some(data) = cache.borrow_mut().as_mut() {
                                        let target = match tab.as_str() {
                                            "liked" => &mut data.liked_videos,
                                            "saved" => &mut data.saved_videos,
                                            _ => &mut data.videos,
                                        };
                                        target.extend(page.videos);
                                        state.cursors.insert(tab, page.next_cursor);
                                    }
                                    drop(state);
                                    render();
                                }
                                Err(error) => {
                                    status.set_text(&format!("Falha ao carregar mais vídeos: {error}"));
                                }
                            }
                        }
                        Err(mpsc::TryRecvError::Empty) => break,
                        Err(mpsc::TryRecvError::Disconnected) => return glib::ControlFlow::Break,
                    }
                }
                glib::ControlFlow::Continue
            });
        }
        let load_profile_more: Rc<dyn Fn()> = {
            let state = profile_pagination.clone();
            let tab = profile_current.clone();
            let session = session.clone();
            let sender = profile_page_sender.clone();
            let status = profile_status.clone();
            Rc::new(move || {
                let Some(session_data) = session.borrow().clone() else { return; };
                let (account_id, tab, cursor) = {
                    let mut state = state.borrow_mut();
                    let tab = tab.borrow().clone();
                    if state.loading { return; }
                    let Some(cursor) = state.cursors.get(&tab).cloned().flatten() else { return; };
                    state.loading = true;
                    (state.account_id.clone(), tab, cursor)
                };
                status.set_text("Carregando mais vídeos…");
                let sender = sender.clone();
                std::thread::spawn(move || {
                    let result = loops_core::api::fetch_profile_video_page(&session_data, account_id.as_deref(), &tab, &cursor);
                    let _ = sender.send(ProfilePageEvent { account_id, tab, result });
                });
            })
        };
        *profile_load_more_ref.borrow_mut() = Some(load_profile_more.clone());
        {
            let adjustment = profile_scroll.vadjustment();
            let load = load_profile_more.clone();
            adjustment.connect_value_changed(move |adjustment| {
                let remaining = adjustment.upper() - (adjustment.value() + adjustment.page_size());
                if remaining < 320.0 { load(); }
            });
        }
        let profile_loader: Rc<dyn Fn(Option<String>)> = {
            let session = session.clone();
            let sender = profile_sender.clone();
            let status = profile_status.clone();
            let pages = pages.clone();
            let pagination = profile_pagination.clone();
            Rc::new(move |account_id| {
                pages.set_visible_child_name("Profile");
                let Some(session_data) = session.borrow().clone() else {
                    status.set_text("Entre para carregar este perfil.");
                    return;
                };
                {
                    let mut state = pagination.borrow_mut();
                    state.account_id = account_id.clone();
                    state.is_self = account_id.is_none() || session_data.account.as_ref().is_some_and(|account| account.id == account_id.as_deref().unwrap_or_default());
                    state.cursors.clear();
                    state.loading = false;
                }
                status.set_text("Carregando perfil e vídeos…");
                let sender = sender.clone();
                std::thread::spawn(move || {
                    let _ = sender.send(ProfileEvent(loops_core::api::fetch_profile(&session_data, account_id.as_deref())));
                });
            })
        };
        *profile_loader_ref.borrow_mut() = Some(profile_loader.clone());
        let explore_scroll = gtk::ScrolledWindow::new();
        explore_scroll.set_vexpand(true);
        explore_scroll.set_hexpand(true);
        let explore_page = gtk::Box::new(gtk::Orientation::Vertical, 14);
        explore_page.set_margin_top(20);
        explore_page.set_margin_bottom(24);
        explore_page.set_margin_start(24);
        explore_page.set_margin_end(24);
        explore_scroll.set_child(Some(&explore_page));

        explore_page.append(&gtk::Label::new(Some("Explorar · Criadores, tags e vídeos em alta")));
        explore_page.append(&gtk::Label::new(Some("Perfis sugeridos para você")));
        let creators_scroll = gtk::ScrolledWindow::new();
        creators_scroll.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Never);
        creators_scroll.set_min_content_height(140);
        let creators_row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        creators_scroll.set_child(Some(&creators_row));
        explore_page.append(&creators_scroll);

        explore_page.append(&gtk::Label::new(Some("Hashtags em destaque")));
        let tag_scroll = gtk::ScrolledWindow::new();
        tag_scroll.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Never);
        let tag_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        tag_scroll.set_child(Some(&tag_row));
        explore_page.append(&tag_scroll);

        explore_page.append(&gtk::Label::new(Some("Vídeos em alta")));
        let explore_status = gtk::Label::new(Some("Carregando…"));
        explore_status.set_halign(gtk::Align::Start);
        explore_page.append(&explore_status);

        let explore_grid = gtk::FlowBox::new();
        explore_grid.set_selection_mode(gtk::SelectionMode::None);
        explore_grid.set_min_children_per_line(3);
        explore_grid.set_max_children_per_line(7);
        explore_grid.set_homogeneous(true);
        explore_page.append(&explore_grid);
        pages.add_named(&explore_scroll, Some("Explore"));
        let (explore_data_sender, explore_data_receiver) = mpsc::channel::<ExploreDataEvent>();
        let (explore_feed_sender, explore_feed_receiver) = mpsc::channel::<ExploreFeedEvent>();
        let explore_tag = Rc::new(RefCell::new(None::<String>));
        let explore_cursor = Rc::new(RefCell::new(None::<String>));
        let explore_loading = Rc::new(Cell::new(false));
        let explore_videos = Rc::new(RefCell::new(Vec::<loops_core::Video>::new()));
        let explore_loader: Rc<dyn Fn(Option<String>, bool)> = {
            let tag = explore_tag.clone();
            let loading = explore_loading.clone();
            let session = session.clone();
            let sender = explore_feed_sender.clone();
            let status = explore_status.clone();
            Rc::new(move |cursor, append| {
                if append && loading.get() { return; }
                let Some(session) = session.borrow().clone() else { status.set_text("Entre para explorar."); return; };
                let tag_value = tag.borrow().clone();
                loading.set(true);
                if let Some(ref t) = tag_value {
                    status.set_text(&format!("Carregando vídeos de #{t}…"));
                } else {
                    status.set_text("Carregando vídeos em alta…");
                }
                let sender = sender.clone();
                std::thread::spawn(move || {
                    let result = loops_core::api::fetch_tag_feed(&session, tag_value.as_deref(), cursor.as_deref());
                    let _ = sender.send(ExploreFeedEvent { tag: tag_value, append, result });
                });
            })
        };
        {
            let rows = creators_row.clone();
            let tags = tag_row.clone();
            let current_tag = explore_tag.clone();
            let cursor = explore_cursor.clone();
            let videos = explore_videos.clone();
            let grid = explore_grid.clone();
            let loader = explore_loader.clone();
            let status = explore_status.clone();
            let explore_profile_loader = profile_loader_ref.clone();
            glib::timeout_add_local(Duration::from_millis(100), move || {
                loop {
                    match explore_data_receiver.try_recv() {
                        Ok(ExploreDataEvent(Ok(data))) => {
                            while let Some(row) = rows.first_child() { rows.remove(&row); }
                            while let Some(row) = tags.first_child() { tags.remove(&row); }
                            for account in data.accounts {
                                let card = gtk::Box::new(gtk::Orientation::Vertical, 6);
                                card.add_css_class("creator-card");
                                card.set_size_request(140, 140);
                                card.set_halign(gtk::Align::Center);

                                let avatar_widget = make_avatar(account.avatar.as_deref(), 52);
                                card.append(&avatar_widget);

                                let name = if account.display_name.is_empty() { account.username.clone() } else { account.display_name.clone() };
                                let profile_button = gtk::Button::new();
                                let profile_label = gtk::Label::new(Some(&name));
                                profile_label.set_wrap(true);
                                profile_label.set_justify(gtk::Justification::Center);
                                profile_label.set_max_width_chars(14);
                                profile_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
                                profile_button.set_child(Some(&profile_label));
                                profile_button.add_css_class("flat");
                                let profile_loader = explore_profile_loader.clone();
                                let profile_id = account.id.clone();
                                profile_button.connect_clicked(move |_| {
                                    if let Some(load) = profile_loader.borrow().as_ref() { load(Some(profile_id.clone())); }
                                });
                                card.append(&profile_button);

                                let follow = gtk::Button::with_label(if account.is_following { "✓ Seguindo" } else { "Seguir" });
                                follow.add_css_class("pill");
                                if account.is_following {
                                    follow.add_css_class("suggested-action");
                                }
                                let account_id = account.id.clone();
                                follow.connect_clicked(move |button| {
                                    button.set_sensitive(false);
                                    button.set_label("✓ Seguindo");
                                    if let Some(session) = loops_core::session_path().ok().and_then(|path| loops_core::load_session(path).ok().flatten()) {
                                        let id = account_id.clone();
                                        std::thread::spawn(move || { let _ = loops_core::api::set_account_following(&session, &id, true); });
                                    }
                                });
                                card.append(&follow);
                                rows.append(&card);
                            }
                            if let Some((first_tag, _)) = data.tags.first() { *current_tag.borrow_mut() = Some(first_tag.clone()); }
                            let tag_buttons = Rc::new(RefCell::new(Vec::<(String, gtk::Button)>::new()));
                            for (tag, count) in data.tags {
                                let button = gtk::Button::with_label(&format!("#{tag} · {count}"));
                                button.add_css_class("tag-pill");
                                if current_tag.borrow().as_deref() == Some(tag.as_str()) {
                                    button.add_css_class("suggested-action");
                                }
                                tag_buttons.borrow_mut().push((tag.clone(), button.clone()));
                                let current_tag = current_tag.clone();
                                let cursor = cursor.clone();
                                let videos = videos.clone();
                                let grid = grid.clone();
                                let loader = loader.clone();
                                let peers = tag_buttons.clone();
                                button.connect_clicked(move |_| {
                                    for (t, btn) in peers.borrow().iter() {
                                        if t == &tag {
                                            btn.add_css_class("suggested-action");
                                        } else {
                                            btn.remove_css_class("suggested-action");
                                        }
                                    }
                                    *current_tag.borrow_mut() = Some(tag.clone());
                                    *cursor.borrow_mut() = None;
                                    videos.borrow_mut().clear();
                                    while let Some(child) = grid.first_child() { grid.remove(&child); }
                                    loader(None, false);
                                });
                                tags.append(&button);
                            }
                            loader(None, false);
                        }
                        Ok(ExploreDataEvent(Err(error))) => status.set_text(&format!("Falha ao carregar Explorar: {error}")),
                        Err(mpsc::TryRecvError::Empty) => break,
                        Err(mpsc::TryRecvError::Disconnected) => return glib::ControlFlow::Break,
                    }
                }
                glib::ControlFlow::Continue
            });
        }
        {
            let loading = explore_loading.clone();
            let cursor = explore_cursor.clone();
            let videos = explore_videos.clone();
            let grid = explore_grid.clone();
            let status = explore_status.clone();
            let tag = explore_tag.clone();
            let feed_videos = feed_videos.clone();
            let renderer = render_video.clone();
            let stack = pages.clone();
            let feed_index = feed_index.clone();
            glib::timeout_add_local(Duration::from_millis(100), move || {
                loop {
                    match explore_feed_receiver.try_recv() {
                        Ok(event) if event.tag == *tag.borrow() => {
                            loading.set(false);
                            match event.result {
                                Ok(page) => {
                                    *cursor.borrow_mut() = page.next_cursor;
                                    let start = videos.borrow().len();
                                    if event.append { videos.borrow_mut().extend(page.videos); }
                                    else { *videos.borrow_mut() = page.videos; }
                                    let all = videos.borrow().clone();
                                    let tag_prefix = tag.borrow().as_ref().map(|t| format!("#{t} · ")).unwrap_or_default();
                                    if all.is_empty() {
                                        status.set_text(&format!("{tag_prefix}Nenhum vídeo encontrado."));
                                    } else {
                                        status.set_text(&format!(
                                            "{tag_prefix}{} vídeos{}",
                                            all.len(),
                                            if cursor.borrow().is_some() { " (role para mais)" } else { "" }
                                        ));
                                    }
                                    for item in all.iter().skip(if event.append { start } else { 0 }) {
                                        let card = create_video_grid_card(item, &feed_videos, &feed_index, &renderer, &stack);
                                        grid.insert(&card, -1);
                                    }
                                }
                                Err(error) => status.set_text(&format!("Falha ao carregar vídeos: {error}")),
                            }
                        }
                        Ok(_) => continue,
                        Err(mpsc::TryRecvError::Empty) => break,
                        Err(mpsc::TryRecvError::Disconnected) => return glib::ControlFlow::Break,
                    }
                }
                glib::ControlFlow::Continue
            });
        }
        {
            let loader = explore_loader.clone();
            let cursor = explore_cursor.clone();
            let loading = explore_loading.clone();
            explore_scroll.vadjustment().connect_value_changed(move |adjustment| {
                if !loading.get() && cursor.borrow().is_some()
                    && adjustment.upper() - (adjustment.value() + adjustment.page_size()) < 260.0 {
                    loader(cursor.borrow().clone(), true);
                }
            });
        }
        let relations_page = gtk::Box::new(gtk::Orientation::Vertical, 12);
        relations_page.set_margin_top(24);
        relations_page.set_margin_start(24);
        relations_page.set_margin_end(24);
        relations_page.set_vexpand(true);
        relations_page.append(&gtk::Label::new(Some("Seguindo e sugestões")));
        let relations_tabs = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let relations_status = gtk::Label::new(Some("Selecione uma aba para carregar contas."));
        relations_status.set_halign(gtk::Align::Start);
        let relations_scroll = gtk::ScrolledWindow::new();
        relations_scroll.set_vexpand(true);
        let relations_grid = gtk::FlowBox::new();
        relations_grid.set_selection_mode(gtk::SelectionMode::None);
        relations_grid.set_min_children_per_line(2);
        relations_grid.set_max_children_per_line(6);
        relations_grid.set_homogeneous(true);
        relations_grid.set_row_spacing(10);
        relations_grid.set_column_spacing(10);
        relations_scroll.set_child(Some(&relations_grid));
        relations_page.append(&relations_tabs);
        relations_page.append(&relations_status);
        relations_page.append(&relations_scroll);
        pages.add_named(&relations_page, Some("Following"));
        let relations_current = Rc::new(Cell::new(false));
        let (relations_sender, relations_receiver) = mpsc::channel::<RelationsEvent>();
        let (relation_follow_sender, relation_follow_receiver) = mpsc::channel::<RelationFollowEvent>();
        let relation_follow_buttons = Rc::new(RefCell::new(Vec::<(String, gtk::Button)>::new()));
        for (label, suggested) in [("Seguindo", false), ("Sugestões", true)] {
            let tab = gtk::Button::with_label(label);
            relations_tabs.append(&tab);
            let selected = relations_current.clone();
            let session = session.clone();
            let sender = relations_sender.clone();
            let status = relations_status.clone();
            tab.connect_clicked(move |_| {
                selected.set(suggested);
                let Some(session) = session.borrow().clone() else { status.set_text("Entre para ver suas contas."); return; };
                status.set_text("Carregando contas…");
                let sender = sender.clone();
                std::thread::spawn(move || {
                    let result = loops_core::api::fetch_relations(&session, suggested);
                    let _ = sender.send(RelationsEvent(suggested, result));
                });
            });
        }
        {
            let current = relations_current.clone();
            let grid = relations_grid.clone();
            let status = relations_status.clone();
            let session = session.clone();
            let follow_buttons = relation_follow_buttons.clone();
            let follow_receiver = relation_follow_receiver;
            let relations_profile_loader = profile_loader_ref.clone();
            glib::timeout_add_local(Duration::from_millis(100), move || {
                loop {
                    match follow_receiver.try_recv() {
                        Ok(RelationFollowEvent(id, result)) => {
                            if let Some((_, button)) = follow_buttons.borrow().iter().find(|(button_id, _)| button_id == &id) {
                                button.set_sensitive(true);
                                button.set_label(if result.is_ok() { "✓ Seguindo" } else { "Tentar novamente" });
                            }
                        }
                        Err(mpsc::TryRecvError::Empty) => {}
                        Err(mpsc::TryRecvError::Disconnected) => return glib::ControlFlow::Break,
                    }
                    match relations_receiver.try_recv() {
                        Ok(RelationsEvent(suggested, result)) if current.get() == suggested => {
                            while let Some(child) = grid.first_child() { grid.remove(&child); }
                            match result {
                                Ok(accounts) if accounts.is_empty() => status.set_text("Nenhuma conta encontrada."),
                                Ok(accounts) => {
                                    status.set_text(&format!("{} contas", accounts.len()));
                                    follow_buttons.borrow_mut().clear();
                                    for account in accounts {
                                        let card = gtk::Box::new(gtk::Orientation::Vertical, 8);
                                        card.add_css_class("creator-card");
                                        card.set_size_request(190, 190);
                                        card.set_halign(gtk::Align::Center);

                                        let avatar_widget = make_avatar(account.avatar.as_deref(), 56);
                                        card.append(&avatar_widget);

                                        let name = if account.display_name.is_empty() { account.username.clone() } else { account.display_name.clone() };
                                        let name_btn = gtk::Button::new();
                                        name_btn.add_css_class("flat");
                                        let name_label = gtk::Label::new(Some(&name));
                                        name_label.set_halign(gtk::Align::Center);
                                        name_label.set_wrap(true);
                                        name_label.set_max_width_chars(16);
                                        name_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
                                        name_btn.set_child(Some(&name_label));
                                        let profile_loader = relations_profile_loader.clone();
                                        let account_id = account.id.clone();
                                        name_btn.connect_clicked(move |_| {
                                            if let Some(load) = profile_loader.borrow().as_ref() {
                                                load(Some(account_id.clone()));
                                            }
                                        });
                                        card.append(&name_btn);

                                        let handle = gtk::Label::new(Some(&format!("@{}", account.username)));
                                        handle.set_halign(gtk::Align::Center);
                                        handle.add_css_class("dim-label");
                                        card.append(&handle);

                                        if suggested || !account.is_following {
                                            let follow = gtk::Button::with_label(if account.is_following { "✓ Seguindo" } else { "Seguir" });
                                            follow.add_css_class("pill");
                                            if account.is_following {
                                                follow.add_css_class("suggested-action");
                                            }
                                            let id = account.id.clone();
                                            let session = session.borrow().clone();
                                            let sender = relation_follow_sender.clone();
                                            follow_buttons.borrow_mut().push((id.clone(), follow.clone()));
                                            follow.connect_clicked(move |button| {
                                                button.set_sensitive(false);
                                                button.set_label("Seguindo…");
                                                if let Some(session) = session.clone() {
                                                    let id = id.clone();
                                                    let sender = sender.clone();
                                                    std::thread::spawn(move || {
                                                        let result = loops_core::api::set_account_following(&session, &id, true);
                                                        let _ = sender.send(RelationFollowEvent(id, result));
                                                    });
                                                }
                                            });
                                            card.append(&follow);
                                        }
                                        grid.insert(&card, -1);
                                    }
                                }
                                Err(error) => status.set_text(&format!("Falha ao carregar contas: {error}")),
                            }
                        }
                        Ok(_) => continue,
                        Err(mpsc::TryRecvError::Empty) => break,
                        Err(mpsc::TryRecvError::Disconnected) => return glib::ControlFlow::Break,
                    }
                }
                glib::ControlFlow::Continue
            });
        }
        let explore_session = session.clone();
        let explore_sender = explore_data_sender.clone();
        let messages_page = gtk::Box::new(gtk::Orientation::Vertical, 10);
        messages_page.set_margin_top(20);
        messages_page.set_margin_start(20);
        messages_page.set_margin_end(20);
        messages_page.set_margin_bottom(16);
        messages_page.set_vexpand(true);
        messages_page.append(&gtk::Label::new(Some("Mensagens")));
        let dm_search_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let dm_search = gtk::Entry::new();
        dm_search.set_placeholder_text(Some("Buscar pessoas para conversar"));
        dm_search.set_hexpand(true);
        let dm_search_button = gtk::Button::with_label("Buscar");
        dm_search_row.append(&dm_search);
        dm_search_row.append(&dm_search_button);
        messages_page.append(&dm_search_row);
        let dm_tabs = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        messages_page.append(&dm_tabs);
        let dm_status = gtk::Label::new(Some("Caixa de entrada"));
        dm_status.set_halign(gtk::Align::Start);
        messages_page.append(&dm_status);
        let dm_scroll = gtk::ScrolledWindow::new();
        dm_scroll.set_vexpand(true);
        let dm_rows = gtk::Box::new(gtk::Orientation::Vertical, 8);
        dm_scroll.set_child(Some(&dm_rows));
        messages_page.append(&dm_scroll);
        pages.add_named(&messages_page, Some("Messages"));
        let dm_filter = Rc::new(RefCell::new("primary".to_owned()));
        let dm_chat_rows = Rc::new(RefCell::new(None::<(String, gtk::Box)>));
        let (dm_sender, dm_receiver) = mpsc::channel::<DirectMessageEvent>();
        let open_chat: Rc<dyn Fn(loops_core::api::DirectConversation)> = {
            let sender = dm_sender.clone();
            let parent = window.clone();
            let active_chat = dm_chat_rows.clone();
            Rc::new(move |conversation| {
                let chat_window = gtk::Window::builder().transient_for(&parent).modal(true)
                    .title(&conversation.title).default_width(480).default_height(620).build();
                let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
                content.set_margin_top(12); content.set_margin_start(12); content.set_margin_end(12); content.set_margin_bottom(12);
                let scroll = gtk::ScrolledWindow::new(); scroll.set_vexpand(true);
                let rows = gtk::Box::new(gtk::Orientation::Vertical, 8); scroll.set_child(Some(&rows));
                content.append(&scroll);
                let composer = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                let entry = gtk::Entry::new(); entry.set_placeholder_text(Some("Escreva uma mensagem…")); entry.set_hexpand(true);
                let send = gtk::Button::with_label("Enviar"); composer.append(&entry); composer.append(&send); content.append(&composer);
                chat_window.set_child(Some(&content)); chat_window.present();
                *active_chat.borrow_mut() = Some((conversation.id.clone(), rows.clone()));
                if let Some(session) = loops_core::session_path().ok().and_then(|path| loops_core::load_session(path).ok().flatten()) {
                    let sender = sender.clone(); let id = conversation.id.clone();
                    std::thread::spawn(move || { let result = loops_core::api::fetch_dm_messages(&session, &id); let _ = sender.send(DirectMessageEvent::ChatLoaded(id, result)); });
                }
                let sender = sender.clone();
                let conv_id = conversation.id.clone();
                send.connect_clicked(move |_| {
                    let text = entry.text().trim().to_owned();
                    if text.is_empty() { return; }
                    entry.set_text("");
                    let Some(session) = loops_core::session_path().ok().and_then(|path| loops_core::load_session(path).ok().flatten()) else { return; };
                    let sender = sender.clone(); let id = conv_id.clone();
                    std::thread::spawn(move || {
                        let result = loops_core::api::send_dm_message(&session, &id, &text)
                            .and_then(|_| loops_core::api::fetch_dm_messages(&session, &id));
                        let _ = sender.send(DirectMessageEvent::ChatLoaded(id, result));
                    });
                });
            })
        };
        for (label, key) in [("Caixa de entrada", "primary"), ("Solicitações", "requests"), ("Ocultos", "hidden")] {
            let tab = gtk::Button::with_label(label); dm_tabs.append(&tab);
            let filter = dm_filter.clone(); let session = session.clone(); let sender = dm_sender.clone(); let status = dm_status.clone();
            tab.connect_clicked(move |_| {
                *filter.borrow_mut() = key.to_owned();
                let Some(session) = session.borrow().clone() else { status.set_text("Entre para ver suas mensagens."); return; };
                status.set_text("Carregando conversas…"); let sender = sender.clone(); let key = key.to_owned();
                std::thread::spawn(move || { let result = loops_core::api::fetch_dm_conversations(&session, &key); let _ = sender.send(DirectMessageEvent::Conversations(key, result)); });
            });
        }
        {
            let entry = dm_search.clone(); let session = session.clone(); let sender = dm_sender.clone(); let status = dm_status.clone();
            let run_search: Rc<dyn Fn()> = Rc::new(move || {
                let query = entry.text().trim().to_owned(); if query.is_empty() { return; }
                let Some(session) = session.borrow().clone() else { status.set_text("Entre para buscar contatos."); return; };
                status.set_text("Buscando pessoas…"); let sender = sender.clone(); let query2 = query.clone();
                std::thread::spawn(move || { let result = loops_core::api::search_dm_contacts(&session, &query); let _ = sender.send(DirectMessageEvent::Contacts(query2, result)); });
            });
            let callback = run_search.clone(); dm_search_button.connect_clicked(move |_| callback());
            dm_search.connect_activate(move |_| run_search());
        }
        {
            let rows = dm_rows.clone(); let status = dm_status.clone(); let filter = dm_filter.clone();
            let search = dm_search.clone(); let open = open_chat.clone(); let active_chat = dm_chat_rows.clone();
            let sender_for_poll = dm_sender.clone();
            glib::timeout_add_local(Duration::from_millis(100), move || {
                loop {
                    match dm_receiver.try_recv() {
                        Ok(DirectMessageEvent::Conversations(kind, result)) if *filter.borrow() == kind && search.text().trim().is_empty() => {
                            while let Some(row) = rows.first_child() { rows.remove(&row); }
                            match result {
                                Ok(conversations) => {
                                    status.set_text(&format!("{} conversas", conversations.len()));
                                    for conversation in conversations {
                                        let card = gtk::Box::new(gtk::Orientation::Horizontal, 8); card.add_css_class("comment-card");
                                        let info = gtk::Box::new(gtk::Orientation::Vertical, 4); info.set_hexpand(true);
                                        let title = gtk::Label::new(Some(&conversation.title)); title.set_halign(gtk::Align::Start); title.add_css_class("heading"); info.append(&title);
                                        let preview = gtk::Label::new(Some(&conversation.preview)); preview.set_halign(gtk::Align::Start); preview.set_wrap(true); preview.add_css_class("dim-label"); info.append(&preview); card.append(&info);
                                        let conversation_id = conversation.id.clone(); let current_kind = kind.clone();
                                        let action = match kind.as_str() { "requests" => Some(("Aceitar", "accept")), "hidden" => Some(("Mostrar", "unhide")), _ => Some(("Ocultar", "hide")) };
                                        if let Some((label, operation)) = action {
                                            let button = gtk::Button::with_label(label); let id = conversation_id.clone();
                                            let sender = sender_for_poll.clone(); let filter_name = kind.clone();
                                            button.connect_clicked(move |_| {
                                                let Some(session) = loops_core::session_path().ok().and_then(|path| loops_core::load_session(path).ok().flatten()) else { return; };
                                                let id = id.clone(); let operation = operation.to_owned(); let sender = sender.clone(); let filter_name = filter_name.clone();
                                                std::thread::spawn(move || {
                                                    match loops_core::api::dm_conversation_action(&session, &id, &operation) {
                                                        Ok(()) => { let result = loops_core::api::fetch_dm_conversations(&session, &filter_name); let _ = sender.send(DirectMessageEvent::Conversations(filter_name, result)); }
                                                        Err(error) => { let _ = sender.send(DirectMessageEvent::Error(error)); }
                                                    }
                                                });
                                            }); card.append(&button);
                                        }
                                        let open_button = gtk::Button::with_label("Abrir"); let conversation = conversation.clone(); let open = open.clone();
                                        open_button.connect_clicked(move |_| open(conversation.clone())); card.append(&open_button);
                                        let row = gtk::Box::new(gtk::Orientation::Horizontal, 0); row.append(&card); rows.append(&row);
                                        let _ = (current_kind, active_chat.borrow().as_ref().map(|item| item.0.clone()));
                                    }
                                }
                                Err(error) => status.set_text(&format!("Falha ao carregar conversas: {error}")),
                            }
                        }
                        Ok(DirectMessageEvent::Contacts(query, result)) if search.text().trim() == query => {
                            while let Some(row) = rows.first_child() { rows.remove(&row); }
                            match result {
                                Ok(accounts) => {
                                    status.set_text(&format!("{} pessoas encontradas", accounts.len()));
                                    for account in accounts {
                                        let card = gtk::Box::new(gtk::Orientation::Horizontal, 10); card.add_css_class("comment-card");
                                        let name = if account.display_name.is_empty() { account.username.clone() } else { account.display_name.clone() };
                                        let label = gtk::Label::new(Some(&format!("{name}  @{}", account.username))); label.set_hexpand(true); label.set_halign(gtk::Align::Start); card.append(&label);
                                        let button = gtk::Button::with_label("Mensagem");
                                        let sender = sender_for_poll.clone(); let account_id = account.id.clone();
                                        button.connect_clicked(move |_| {
                                            let Some(session) = loops_core::session_path().ok().and_then(|path| loops_core::load_session(path).ok().flatten()) else { return; };
                                            let sender = sender.clone(); let account_id = account_id.clone();
                                            std::thread::spawn(move || { match loops_core::api::dm_lookup(&session, &account_id) { Ok(conversation) => { let _ = sender.send(DirectMessageEvent::OpenConversation(conversation)); }, Err(error) => { let _ = sender.send(DirectMessageEvent::Error(error)); } } });
                                        }); card.append(&button); rows.append(&card);
                                    }
                                }
                                Err(error) => status.set_text(&format!("Falha na busca: {error}")),
                            }
                        }
                        Ok(DirectMessageEvent::OpenConversation(conversation)) => open(conversation),
                        Ok(DirectMessageEvent::ChatLoaded(id, result)) => {
                            let Some((active_id, chat_rows)) = active_chat.borrow().clone() else { continue; };
                            if active_id != id { continue; }
                            while let Some(row) = chat_rows.first_child() { chat_rows.remove(&row); }
                            match result { Ok(messages) => for message in messages { let label = gtk::Label::new(Some(&message.body)); label.set_wrap(true); label.set_halign(gtk::Align::Start); label.add_css_class("comment-card"); chat_rows.append(&label); }, Err(error) => status.set_text(&format!("Falha ao carregar mensagens: {error}")) }
                        }
                        Ok(DirectMessageEvent::Error(error)) => status.set_text(&error),
                        Ok(_) => continue,
                        Err(mpsc::TryRecvError::Empty) => break,
                        Err(mpsc::TryRecvError::Disconnected) => return glib::ControlFlow::Break,
                    }
                }
                glib::ControlFlow::Continue
            });
        }
        let create_page = gtk::Box::new(gtk::Orientation::Vertical, 14);
        create_page.set_margin_top(20);
        create_page.set_margin_start(24);
        create_page.set_margin_end(24);
        create_page.set_margin_bottom(20);
        create_page.set_vexpand(true);
        let create_title = gtk::Label::new(Some("Publicar vídeo"));
        create_title.add_css_class("title-1");
        create_page.append(&create_title);
        let create_scroll = gtk::ScrolledWindow::new();
        create_scroll.set_vexpand(true);
        let create_content = gtk::Box::new(gtk::Orientation::Vertical, 12);
        create_content.set_halign(gtk::Align::Center);
        create_content.set_valign(gtk::Align::Center);
        create_content.set_size_request(440, -1);
        create_scroll.set_child(Some(&create_content));
        create_page.append(&create_scroll);
        let create_preview = gtk::Video::new();
        create_preview.set_size_request(280, 380);
        create_preview.set_loop(true);
        create_preview.set_autoplay(true);
        create_preview.connect_media_stream_notify(move |v| {
            if let Some(stream) = v.media_stream() {
                stream.set_muted(false);
                stream.set_volume(1.0);
            }
        });
        create_content.append(&create_preview);
        let create_file_label = gtk::Label::new(Some("Selecione um arquivo de vídeo (MP4/WebM)"));
        create_file_label.set_wrap(true);
        create_content.append(&create_file_label);
        let choose_video = gtk::Button::with_label("Escolher arquivo…");
        create_content.append(&choose_video);
        let caption_entry = gtk::Entry::new();
        caption_entry.set_placeholder_text(Some("Escreva uma legenda…"));
        create_content.append(&caption_entry);
        let publish_video = gtk::Button::with_label("Publicar vídeo");
        publish_video.add_css_class("suggested-action");
        create_content.append(&publish_video);
        let create_status = gtk::Label::new(None);
        create_status.set_wrap(true);
        create_status.set_selectable(true);
        create_content.append(&create_status);
        pages.add_named(&create_page, Some("Create"));
        let selected_video = Rc::new(RefCell::new(None::<std::path::PathBuf>));
        {
            let parent = window.clone();
            let selected = selected_video.clone();
            let preview = create_preview.clone();
            let label = create_file_label.clone();
            let status = create_status.clone();
            choose_video.connect_clicked(move |_| {
                let chooser = gtk::FileChooserNative::new(Some("Escolher vídeo"), Some(&parent), gtk::FileChooserAction::Open, Some("Abrir"), Some("Cancelar"));
                let filter = gtk::FileFilter::new();
                filter.set_name(Some("Vídeos MP4 ou WebM"));
                filter.add_mime_type("video/mp4");
                filter.add_mime_type("video/webm");
                filter.add_mime_type("video/quicktime");
                chooser.add_filter(&filter);
                let selected = selected.clone(); let preview = preview.clone(); let label = label.clone(); let status = status.clone();
                chooser.connect_response(move |chooser, response| {
                    if response == gtk::ResponseType::Accept {
                        if let Some(path) = chooser.file().and_then(|file| file.path()) {
                            let title = path.file_name().and_then(|name| name.to_str()).unwrap_or("video");
                            label.set_text(&format!("Selecionado: {title}"));
                            preview.set_file(Some(&gio::File::for_path(&path)));
                            preview.set_autoplay(true);
                            *selected.borrow_mut() = Some(path);
                            status.set_text("");
                        } else { status.set_text("Selecione um arquivo local acessível."); }
                    }
                    chooser.destroy();
                });
                chooser.show();
            });
        }
        let (upload_sender, upload_receiver) = mpsc::channel::<UploadEvent>();
        let upload_busy = Rc::new(Cell::new(false));
        {
            let selected = selected_video.clone(); let session = session.clone(); let caption = caption_entry.clone();
            let status = create_status.clone(); let button = publish_video.clone(); let busy = upload_busy.clone(); let sender = upload_sender.clone();
            publish_video.connect_clicked(move |_| {
                if busy.get() { return; }
                let Some(path) = selected.borrow().clone() else { status.set_text("Escolha um arquivo de vídeo primeiro."); return; };
                let Some(session) = session.borrow().clone() else { status.set_text("Entre antes de publicar um vídeo."); return; };
                busy.set(true); button.set_sensitive(false); status.set_text("Enviando vídeo ao servidor…");
                let text = caption.text().trim().to_owned(); let sender = sender.clone();
                std::thread::spawn(move || { let result = loops_core::api::upload_video(&session, &path, &text); let _ = sender.send(UploadEvent(result)); });
            });
        }
        {
            let status = create_status.clone(); let button = publish_video.clone(); let busy = upload_busy.clone();
            let stack = pages.clone(); let requester = feed_requester.clone();
            glib::timeout_add_local(Duration::from_millis(100), move || {
                loop {
                    match upload_receiver.try_recv() {
                        Ok(UploadEvent(Ok(()))) => {
                            busy.set(false); button.set_sensitive(true); status.set_text("Vídeo publicado com sucesso!");
                            stack.set_visible_child_name("Home");
                            if let Some(load_feed) = requester.borrow().as_ref() { load_feed(loops_core::api::FeedScope::ForYou, None, false); }
                        }
                        Ok(UploadEvent(Err(error))) => { busy.set(false); button.set_sensitive(true); status.set_text(&format!("Falha ao publicar: {error}")); }
                        Err(mpsc::TryRecvError::Empty) => break,
                        Err(mpsc::TryRecvError::Disconnected) => return glib::ControlFlow::Break,
                    }
                }
                glib::ControlFlow::Continue
            });
        }
        let studio_page = gtk::Box::new(gtk::Orientation::Vertical, 12);
        studio_page.set_margin_top(20);
        studio_page.set_margin_start(24);
        studio_page.set_margin_end(24);
        studio_page.set_vexpand(true);

        let studio_header = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let studio_back = gtk::Button::from_icon_name("go-previous-symbolic");
        studio_back.set_tooltip_text(Some("Voltar ao perfil"));
        {
            let pages = pages.clone();
            studio_back.connect_clicked(move |_| {
                pages.set_visible_child_name("Profile");
            });
        }
        studio_header.append(&studio_back);
        let studio_title = gtk::Label::new(Some("Loops Studio"));
        studio_title.add_css_class("title-2");
        studio_header.append(&studio_title);
        studio_page.append(&studio_header);

        let studio_controls = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let studio_metric = gtk::DropDown::from_strings(&["Visualizações", "Curtidas", "Comentários", "Compartilhamentos", "Seguidores", "Cliques em links"]);
        let studio_range = gtk::DropDown::from_strings(&["7 dias", "30 dias", "60 dias"]);
        studio_range.set_selected(1);
        let studio_reload = gtk::Button::with_label("Atualizar");
        studio_controls.append(&studio_metric); studio_controls.append(&studio_range); studio_controls.append(&studio_reload);
        studio_page.append(&studio_controls);
        let studio_summary = gtk::Label::new(Some("Carregue métricas do seu perfil."));
        studio_summary.add_css_class("title-3"); studio_summary.set_halign(gtk::Align::Start);
        studio_page.append(&studio_summary);
        let studio_values = Rc::new(RefCell::new(Vec::<f64>::new()));
        let studio_chart = gtk::DrawingArea::new();
        studio_chart.set_content_width(600); studio_chart.set_content_height(260); studio_chart.set_hexpand(true);
        {
            let values = studio_values.clone();
            studio_chart.set_draw_func(move |_area, cr, width, height| {
                let left = 28.0; let right = f64::from(width) - 18.0; let top = 16.0; let bottom = f64::from(height) - 24.0;
                cr.set_source_rgba(0.65, 0.68, 0.73, 0.18); cr.set_line_width(1.0);
                for row in 0..4 { let y = top + (bottom-top) * f64::from(row) / 3.0; cr.move_to(left,y); cr.line_to(right,y); let _ = cr.stroke(); }
                let values = values.borrow(); if values.is_empty() { return; }
                let max = values.iter().copied().fold(1.0_f64, f64::max);
                let points: Vec<(f64,f64)> = values.iter().enumerate().map(|(i,v)| {
                    let x = left + (right-left) * i as f64 / (values.len().saturating_sub(1).max(1)) as f64;
                    (x, bottom - (bottom-top) * 0.88 * (*v / max))
                }).collect();
                cr.move_to(points[0].0, bottom); cr.line_to(points[0].0, points[0].1);
                for pair in points.windows(2) { let (x1,y1)=pair[0]; let (x2,y2)=pair[1]; let curve=(x2-x1)*0.42; cr.curve_to(x1+curve,y1,x2-curve,y2,x2,y2); }
                cr.line_to(points.last().unwrap().0,bottom); cr.close_path(); cr.set_source_rgba(0.94,0.17,0.34,0.14); let _ = cr.fill();
                cr.move_to(points[0].0, points[0].1);
                for pair in points.windows(2) { let (x1,y1)=pair[0]; let (x2,y2)=pair[1]; let curve=(x2-x1)*0.42; cr.curve_to(x1+curve,y1,x2-curve,y2,x2,y2); }
                cr.set_source_rgb(0.94,0.17,0.34); cr.set_line_width(3.0); let _ = cr.stroke();
            });
        }
        studio_page.append(&studio_chart);
        let playlist_button = gtk::Button::with_label("Gerenciar playlists");
        playlist_button.set_halign(gtk::Align::Start);
        studio_page.append(&playlist_button);
        let studio_status = gtk::Label::new(None); studio_status.set_wrap(true); studio_status.set_halign(gtk::Align::Start); studio_status.add_css_class("dim-label"); studio_page.append(&studio_status);
        pages.add_named(&studio_page, Some("Loops Studio"));
        {
            let parent = window.clone();
            let session = session.clone();
            playlist_button.connect_clicked(move |_| {
                let dialog = gtk::Window::builder().transient_for(&parent).modal(true).title("Playlists do Studio").default_width(560).default_height(560).build();
                let body = gtk::Box::new(gtk::Orientation::Vertical, 10);
                body.set_margin_top(16); body.set_margin_bottom(16); body.set_margin_start(16); body.set_margin_end(16);
                let controls = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                let name = gtk::Entry::new(); name.set_placeholder_text(Some("Nome da playlist")); name.set_hexpand(true);
                let description = gtk::Entry::new(); description.set_placeholder_text(Some("Descrição"));
                let create = gtk::Button::with_label("Criar"); controls.append(&name); controls.append(&description); controls.append(&create); body.append(&controls);
                let status = gtk::Label::new(Some("Carregando playlists…")); status.set_halign(gtk::Align::Start); body.append(&status);
                let scroll = gtk::ScrolledWindow::new(); scroll.set_vexpand(true);
                let rows = gtk::Box::new(gtk::Orientation::Vertical, 8); scroll.set_child(Some(&rows)); body.append(&scroll);
                dialog.set_child(Some(&body)); dialog.present();
                let (sender, receiver) = mpsc::channel::<PlaylistUiEvent>();
                if let Some(session_data) = session.borrow().clone() {
                    let sender = sender.clone();
                    std::thread::spawn(move || { let result = loops_core::api::fetch_playlists(&session_data); let _ = sender.send(PlaylistUiEvent::Loaded(result)); });
                }
                {
                    let session = session.clone(); let sender = sender.clone(); let name = name.clone(); let description = description.clone(); let status = status.clone();
                    create.connect_clicked(move |_| {
                        let playlist_name = name.text().trim().to_owned(); if playlist_name.is_empty() { status.set_text("Informe um nome."); return; }
                        let Some(session_data) = session.borrow().clone() else { return; };
                        let desc = description.text().trim().to_owned(); let sender = sender.clone(); status.set_text("Criando playlist…");
                        std::thread::spawn(move || { let result = loops_core::api::create_playlist(&session_data, &playlist_name, &desc); let _ = sender.send(PlaylistUiEvent::Changed(result)); });
                    });
                }
                let rows_for_poll = rows.clone(); let status_for_poll = status.clone(); let session_for_poll = session.clone(); let sender_for_poll = sender.clone();
                glib::timeout_add_local(Duration::from_millis(100), move || {
                    loop { match receiver.try_recv() {
                        Ok(PlaylistUiEvent::Loaded(result)) => {
                            while let Some(row) = rows_for_poll.first_child() { rows_for_poll.remove(&row); }
                            match result {
                                Ok(playlists) => {
                                    status_for_poll.set_text(&format!("{} playlists", playlists.len()));
                                    for playlist in playlists {
                                        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8); row.add_css_class("comment-card");
                                        let label = gtk::Label::new(Some(&format!("{} · {} vídeos", playlist.name, playlist.videos_count))); label.set_hexpand(true); label.set_halign(gtk::Align::Start); row.append(&label);
                                        let remove = gtk::Button::with_label("Excluir"); let id = playlist.id.clone(); let session = session_for_poll.clone(); let sender = sender_for_poll.clone();
                                        remove.connect_clicked(move |button| {
                                            button.set_sensitive(false); let id = id.clone(); let sender = sender.clone();
                                            if let Some(session_data) = session.borrow().clone() { std::thread::spawn(move || { let result = loops_core::api::delete_playlist(&session_data, &id); let _ = sender.send(PlaylistUiEvent::Changed(result)); }); }
                                        }); row.append(&remove); rows_for_poll.append(&row);
                                    }
                                }
                                Err(error) => status_for_poll.set_text(&format!("Falha ao carregar playlists: {error}")),
                            }
                        }
                        Ok(PlaylistUiEvent::Changed(Ok(()))) => {
                            status_for_poll.set_text("Atualizando playlists…");
                            if let Some(session_data) = session_for_poll.borrow().clone() { let sender = sender_for_poll.clone(); std::thread::spawn(move || { let result = loops_core::api::fetch_playlists(&session_data); let _ = sender.send(PlaylistUiEvent::Loaded(result)); }); }
                        }
                        Ok(PlaylistUiEvent::Changed(Err(error))) => status_for_poll.set_text(&format!("Falha na operação: {error}")),
                        Err(mpsc::TryRecvError::Empty) => break,
                        Err(mpsc::TryRecvError::Disconnected) => return glib::ControlFlow::Break,
                    }}
                    glib::ControlFlow::Continue
                });
            });
        }
        let (studio_sender, studio_receiver) = mpsc::channel::<StudioEvent>();
        let studio_loader: Rc<dyn Fn()> = {
            let session = session.clone(); let metric = studio_metric.clone(); let range = studio_range.clone(); let sender = studio_sender.clone(); let status = studio_status.clone();
            Rc::new(move || {
                let Some(session) = session.borrow().clone() else { status.set_text("Entre para abrir o Studio."); return; };
                let metric = ["views", "likes", "comments", "shares", "followers", "links"].get(metric.selected() as usize).unwrap_or(&"views").to_string();
                let days = [7, 30, 60].get(range.selected() as usize).copied().unwrap_or(30);
                status.set_text("Carregando série de desempenho…"); let sender = sender.clone();
                std::thread::spawn(move || { let result = loops_core::api::fetch_analytics(&session, &metric, days); let _ = sender.send(StudioEvent(result)); });
            })
        };
        *studio_loader_ref.borrow_mut() = Some(studio_loader.clone());
        {
            let loader = studio_loader.clone();
            studio_metric.connect_selected_notify(move |_| loader());
        }
        {
            let loader = studio_loader.clone();
            studio_range.connect_selected_notify(move |_| loader());
        }
        {
            let loader = studio_loader.clone(); studio_reload.connect_clicked(move |_| loader());
            let status = studio_status.clone(); let summary = studio_summary.clone(); let values = studio_values.clone(); let chart = studio_chart.clone();
            glib::timeout_add_local(Duration::from_millis(100), move || {
                loop { match studio_receiver.try_recv() {
                    Ok(StudioEvent(Ok(series))) => { summary.set_text(&format!("Total: {}", series.total)); *values.borrow_mut() = series.values; chart.queue_draw(); status.set_text(&format!("Série diária · {} pontos", series.labels.len())); }
                    Ok(StudioEvent(Err(error))) => { *values.borrow_mut() = Vec::new(); chart.queue_draw(); status.set_text(&format!("Métricas indisponíveis: {error}")); }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => return glib::ControlFlow::Break,
                }}
                glib::ControlFlow::Continue
            });
        }
        let notification_badge = gtk::Label::new(None);
        notification_badge.add_css_class("notification-count-badge");
        notification_badge.set_visible(false);
        let dock_buttons = Rc::new(RefCell::new(Vec::<(String, gtk::Button)>::new()));
        let set_active_dock: Rc<dyn Fn(&str)> = {
            let dock_buttons = dock_buttons.clone();
            Rc::new(move |dest: &str| {
                for (name, btn) in dock_buttons.borrow().iter() {
                    if name == dest {
                        btn.add_css_class("active");
                    } else {
                        btn.remove_css_class("active");
                    }
                }
            })
        };
        for (icon, tooltip) in [
            ("go-home-symbolic", "Home"),
            ("find-location-symbolic", "Explore"),
            ("camera-video-symbolic", "Create"),
            ("mail-unread-symbolic", "Messages"),
            ("preferences-system-notifications-symbolic", "Notifications"),
            ("system-users-symbolic", "Following"),
            ("avatar-default-symbolic", "Profile"),
            ("emblem-system-symbolic", "Settings"),
            ("system-search-symbolic", "Search"),
        ] {
            let button = gtk::Button::builder()
                .icon_name(icon)
                .tooltip_text(tooltip)
                .build();
            button.add_css_class("dock-btn");
            dock_buttons.borrow_mut().push((tooltip.to_owned(), button.clone()));
            if tooltip == "Notifications" {
                let overlay = gtk::Overlay::new();
                let image = gtk::Image::from_icon_name(icon);
                overlay.set_child(Some(&image));
                notification_badge.set_halign(gtk::Align::End);
                notification_badge.set_valign(gtk::Align::Start);
                overlay.add_overlay(&notification_badge);
                button.set_child(Some(&overlay));
            }
            let stack = pages.clone();
            let destination = tooltip.to_owned();
            let set_active = set_active_dock.clone();
            let notification_session = session.clone();
            let notification_kind = notification_current.clone();
            let notification_status = notification_status.clone();
            let notification_sender = notification_sender.clone();
            let profile_loader = profile_loader.clone();
            let explore_session = explore_session.clone();
            let explore_sender = explore_sender.clone();
            let explore_status = explore_status.clone();
            let relations_session = session.clone();
            let relations_sender = relations_sender.clone();
            let relations_status = relations_status.clone();
            let relations_current = relations_current.clone();
            let dm_session = session.clone();
            let dm_sender_for_dock = dm_sender.clone();
            let dm_filter_for_dock = dm_filter.clone();
            let dm_status_for_dock = dm_status.clone();
            button.connect_clicked(move |_| {
                set_active(&destination);
                stack.set_visible_child_name(&destination);
                if destination == "Notifications" {
                    let Some(session) = notification_session.borrow().clone() else {
                        notification_status.set_text("Entre para ver suas notificações.");
                        return;
                    };
                    let kind = notification_kind.borrow().clone();
                    notification_status.set_text("Carregando notificações…");
                    let sender = notification_sender.clone();
                    std::thread::spawn(move || {
                        let _ = sender.send(NotificationEvent::Loaded(
                            kind.clone(),
                            loops_core::api::fetch_notifications(&session, &kind),
                        ));
                    });
                }
                if destination == "Profile" {
                    profile_loader(None);
                }
                if destination == "Explore" {
                    let Some(session) = explore_session.borrow().clone() else {
                        explore_status.set_text("Entre para carregar Explorar.");
                        return;
                    };
                    explore_status.set_text("Carregando perfis e hashtags…");
                    let sender = explore_sender.clone();
                    std::thread::spawn(move || {
                        let _ = sender.send(ExploreDataEvent(loops_core::api::fetch_explore_data(&session)));
                    });
                }
                if destination == "Following" {
                    let Some(session) = relations_session.borrow().clone() else {
                        relations_status.set_text("Entre para ver contas.");
                        return;
                    };
                    let suggested = relations_current.get();
                    relations_status.set_text("Carregando contas…");
                    let sender = relations_sender.clone();
                    std::thread::spawn(move || {
                        let result = loops_core::api::fetch_relations(&session, suggested);
                        let _ = sender.send(RelationsEvent(suggested, result));
                    });
                }
                if destination == "Messages" {
                    let Some(session) = dm_session.borrow().clone() else {
                        dm_status_for_dock.set_text("Entre para ver suas mensagens.");
                        return;
                    };
                    let kind = dm_filter_for_dock.borrow().clone();
                    dm_status_for_dock.set_text("Carregando conversas…");
                    let sender = dm_sender_for_dock.clone();
                    std::thread::spawn(move || {
                        let result = loops_core::api::fetch_dm_conversations(&session, &kind);
                        let _ = sender.send(DirectMessageEvent::Conversations(kind, result));
                    });
                }
            });
            dock.append(&button);
        }
        {
            let set_active = set_active_dock.clone();
            pages.connect_visible_child_name_notify(move |stack| {
                if let Some(name) = stack.visible_child_name() {
                    set_active(name.as_str());
                }
            });
        }
        set_active_dock("Home");
        let (notification_poll_sender, notification_poll_receiver) = mpsc::channel::<NotificationPollEvent>();
        let notification_poll_busy = Arc::new(AtomicBool::new(false));
        let request_notifications: Rc<dyn Fn()> = {
            let session = session.clone();
            let sender = notification_poll_sender.clone();
            let busy = notification_poll_busy.clone();
            Rc::new(move || {
                if busy.swap(true, Ordering::AcqRel) { return; }
                let Some(session_data) = session.borrow().clone() else { busy.store(false, Ordering::Release); return; };
                let sender = sender.clone(); let busy = busy.clone();
                std::thread::spawn(move || {
                    let result = loops_core::api::fetch_unread_notification_count(&session_data)
                        .and_then(|count| loops_core::api::fetch_notifications(&session_data, "").map(|items|(count,items)));
                    let _ = sender.send(NotificationPollEvent(result));
                    busy.store(false, Ordering::Release);
                });
            })
        };
        let known_notification_ids = Rc::new(RefCell::new(HashSet::<String>::new()));
        let notification_snapshot_ready = Rc::new(Cell::new(false));
        {
            let badge = notification_badge.clone();
            let known = known_notification_ids.clone();
            let snapshot = notification_snapshot_ready.clone();
            let application = app.clone();
            glib::timeout_add_local(Duration::from_millis(100), move || {
                loop { match notification_poll_receiver.try_recv() {
                    Ok(NotificationPollEvent(Ok((count,items)))) => {
                        let count_label = if count > 99 { "99+".to_owned() } else { count.to_string() };
                        badge.set_text(&count_label);
                        badge.set_visible(count > 0);
                        if !snapshot.get() {
                            known.borrow_mut().extend(items.iter().map(|item|item.id.clone()).filter(|id|!id.is_empty()));
                            snapshot.set(true);
                            continue;
                        }
                        for item in items.into_iter().filter(|item|!item.read && !item.id.is_empty()) {
                            if known.borrow_mut().insert(item.id.clone()) {
                                let (title,body)=if item.kind.starts_with("system") { ("Aviso do Loops",item.summary.clone()) }
                                    else if item.kind.contains("follow") || item.kind=="followers" { ("Novo seguidor",item.summary.clone()) }
                                    else if item.kind.contains("like") || item.kind=="videoLike" { ("Nova curtida",item.summary.clone()) }
                                    else { ("Nova interação",item.summary.clone()) };
                                let notice=gio::Notification::new(title);notice.set_body(Some(&body));
                                application.send_notification(Some(&item.id),&notice);
                            }
                        }
                        if known.borrow().len()>500 { let keep:HashSet<String>=known.borrow().iter().take(300).cloned().collect();*known.borrow_mut()=keep; }
                    }
                    Ok(NotificationPollEvent(Err(_error))) => {}
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => return glib::ControlFlow::Break,
                }}
                glib::ControlFlow::Continue
            });
            let request = request_notifications.clone();
            request();
            glib::timeout_add_seconds_local(12, move || { request(); glib::ControlFlow::Continue });
        }
        let navigation_back = Rc::new(RefCell::new(Vec::<String>::new()));
        let navigation_forward = Rc::new(RefCell::new(Vec::<String>::new()));
        let navigation_current = Rc::new(RefCell::new(None::<String>));
        let navigation_suppress = Rc::new(Cell::new(false));
        let navigation_delta = Rc::new(Cell::new(0.0f64));
        {
            let back=navigation_back.clone();let forward=navigation_forward.clone();let current=navigation_current.clone();let suppress=navigation_suppress.clone();
            let set_active=set_active_dock.clone();
            pages.connect_visible_child_name_notify(move|stack|{
                let Some(name)=stack.visible_child_name().map(|name|name.to_string())else{return;};
                set_active(&name);
                let previous=current.borrow_mut().replace(name.clone());
                if !suppress.get(){if let Some(previous)=previous.filter(|previous|previous!=&name){let mut back=back.borrow_mut();back.push(previous);let excess=back.len().saturating_sub(80);if excess>0{back.drain(..excess);}forward.borrow_mut().clear();}}
            });
        }
        {
            let scroll=gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES|gtk::EventControllerScrollFlags::KINETIC);
            let delta=navigation_delta.clone();
            scroll.connect_scroll(move|_,dx,dy|{if dx.abs()>dy.abs()*1.15{delta.set(delta.get()+dx);}glib::Propagation::Proceed});
            let stack=pages.clone();let back=navigation_back.clone();let forward=navigation_forward.clone();let delta_end=navigation_delta.clone();let suppress=navigation_suppress.clone();
            scroll.connect_scroll_end(move|_|{
                let movement=delta_end.replace(0.0);if movement.abs()<1.25{return;}
                let source=if movement<0.0{&back}else{&forward};let destination=if movement<0.0{&forward}else{&back};
                let Some(target)=source.borrow_mut().pop()else{return;};
                if let Some(current)=stack.visible_child_name(){destination.borrow_mut().push(current.to_string());}
                suppress.set(true);stack.set_visible_child_name(&target);suppress.set(false);
            });
            pages.add_controller(scroll);
        }
        shell.append(&dock);
        shell.append(&pages);
        toolbar.set_content(Some(&shell));
        window.set_content(Some(&toolbar));
        if session.borrow().is_some() {
            pages.set_visible_child_name("Home");
            set_active_dock("Home");
        } else {
            pages.set_visible_child_name("Login");
            set_active_dock("Login");
        }
        if let Some(service) = register_mpris(app, &window, &active_stream, &active_video, &next_video, &previous_video) {
            *mpris_ref.borrow_mut() = Some(service.clone());
            glib::timeout_add_local(Duration::from_secs(2), move || {
                service.emit_player_state();
                glib::ControlFlow::Continue
            });
        }
        window.present();
        if session.borrow().is_some() {
            if let Some(load_feed) = feed_requester.borrow().as_ref() {
                load_feed(loops_core::api::FeedScope::ForYou, None, false);
            }
        }
    });

    app.run();
}

#[cfg(feature = "gtk-ui")]
struct MprisService {
    connection: gio::DBusConnection,
    stream: std::rc::Rc<std::cell::RefCell<Option<gtk4::MediaFile>>>,
    active_video: std::rc::Rc<std::cell::RefCell<Option<loops_core::Video>>>,
    _registrations: Vec<gio::RegistrationId>,
}

#[cfg(feature = "gtk-ui")]
impl MprisService {
    fn emit_player_state(&self) {
        use gio::prelude::*;
        use gtk4::prelude::*;
        let changed = glib::VariantDict::new(None);
        let stream_borrow = self.stream.borrow();
        let stream_ref = stream_borrow.as_ref();
        let playing = stream_ref.is_some_and(|stream| stream.is_playing());
        let status = if playing {
            "Playing"
        } else if self.active_video.borrow().is_some() {
            "Paused"
        } else {
            "Stopped"
        };
        changed.insert("PlaybackStatus", status);
        changed.insert(
            "Position",
            stream_ref
                .map(|stream| stream.timestamp())
                .unwrap_or_default(),
        );
        let metadata = mpris_metadata(stream_ref, &self.active_video);
        changed.insert_value("Metadata", &metadata);
        drop(stream_borrow);
        let body = glib::Variant::tuple_from_iter([
            "org.mpris.MediaPlayer2.Player".to_variant(),
            changed.end(),
            Vec::<String>::new().to_variant(),
        ]);
        let _ = self.connection.emit_signal(
            None,
            "/org/mpris/MediaPlayer2",
            "org.freedesktop.DBus.Properties",
            "PropertiesChanged",
            Some(&body),
        );
    }
}

#[cfg(feature = "gtk-ui")]
fn register_mpris(
    app: &libadwaita::Application,
    window: &libadwaita::ApplicationWindow,
    stream: &std::rc::Rc<std::cell::RefCell<Option<gtk4::MediaFile>>>,
    active_video: &std::rc::Rc<std::cell::RefCell<Option<loops_core::Video>>>,
    next: &gtk4::Button,
    previous: &gtk4::Button,
) -> Option<std::rc::Rc<MprisService>> {
    use gio::prelude::*;
    use gtk4::prelude::*;
    const BUS_NAME: &str = "org.mpris.MediaPlayer2.Loops";
    const PATH: &str = "/org/mpris/MediaPlayer2";
    const XML: &str = r#"<node>
      <interface name="org.mpris.MediaPlayer2">
        <method name="Raise"/><method name="Quit"/>
        <property name="CanQuit" type="b" access="read"/><property name="CanRaise" type="b" access="read"/>
        <property name="HasTrackList" type="b" access="read"/><property name="Identity" type="s" access="read"/>
        <property name="DesktopEntry" type="s" access="read"/><property name="SupportedUriSchemes" type="as" access="read"/>
        <property name="SupportedMimeTypes" type="as" access="read"/>
      </interface>
      <interface name="org.mpris.MediaPlayer2.Player">
        <method name="Next"/><method name="Previous"/><method name="Pause"/><method name="PlayPause"/>
        <method name="Stop"/><method name="Play"/><method name="Seek"><arg name="Offset" type="x" direction="in"/></method>
        <method name="SetPosition"><arg name="TrackId" type="o" direction="in"/><arg name="Position" type="x" direction="in"/></method>
        <method name="OpenUri"><arg name="Uri" type="s" direction="in"/></method>
        <property name="PlaybackStatus" type="s" access="read"/><property name="LoopStatus" type="s" access="read"/>
        <property name="Rate" type="d" access="read"/><property name="Shuffle" type="b" access="read"/>
        <property name="Metadata" type="a{sv}" access="read"/><property name="Volume" type="d" access="readwrite"/>
        <property name="Position" type="x" access="read"/><property name="MinimumRate" type="d" access="read"/><property name="MaximumRate" type="d" access="read"/>
        <property name="CanGoNext" type="b" access="read"/><property name="CanGoPrevious" type="b" access="read"/>
        <property name="CanPlay" type="b" access="read"/><property name="CanPause" type="b" access="read"/>
        <property name="CanSeek" type="b" access="read"/><property name="CanControl" type="b" access="read"/>
      </interface>
    </node>"#;

    let connection = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).ok()?;
    let request_name = (BUS_NAME, 0u32).to_variant();
    connection
        .call_sync(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "RequestName",
            Some(&request_name),
            None,
            gio::DBusCallFlags::NONE,
            5000,
            gio::Cancellable::NONE,
        )
        .ok()?;
    let node = gio::DBusNodeInfo::for_xml(XML).ok()?;
    let root_info = node.lookup_interface("org.mpris.MediaPlayer2")?;
    let player_info = node.lookup_interface("org.mpris.MediaPlayer2.Player")?;

    let root_window = window.clone();
    let root_app = app.clone();
    let root_connection = connection.clone();
    let root_id = connection
        .register_object(PATH, &root_info)
        .method_call(
            move |_conn, _sender, _path, _iface, method, _params, invocation| {
                match method {
                    "Raise" => root_window.present(),
                    "Quit" => root_app.quit(),
                    _ => {}
                }
                let _keep_connection = &root_connection;
                invocation.return_value(Some(&().to_variant()));
            },
        )
        .property(|_conn, _sender, _path, _iface, property| match property {
            "CanQuit" => false.to_variant(),
            "CanRaise" => true.to_variant(),
            "HasTrackList" => false.to_variant(),
            "Identity" => "Loops".to_variant(),
            "DesktopEntry" => "org.joinloops.Loops".to_variant(),
            "SupportedUriSchemes" => Vec::<String>::new().to_variant(),
            "SupportedMimeTypes" => {
                vec!["video/mp4".to_owned(), "video/webm".to_owned()].to_variant()
            }
            _ => "".to_variant(),
        })
        .build()
        .ok()?;

    let control_stream = stream.clone();
    let next_button = next.clone();
    let previous_button = previous.clone();
    let active = active_video.clone();
    let player_connection = connection.clone();
    let query_stream = stream.clone();
    let query_active = active_video.clone();
    let player_id = connection
        .register_object(PATH, &player_info)
        .method_call(
            move |_conn, _sender, _path, _iface, method, params, invocation| {
                let stream_guard = control_stream.borrow();
                let stream = stream_guard.as_ref();
                match method {
                    "Next" => next_button.emit_clicked(),
                    "Previous" => previous_button.emit_clicked(),
                    "Play" => {
                        if let Some(stream) = stream {
                            stream.play();
                        }
                    }
                    "Pause" | "Stop" => {
                        if let Some(stream) = stream {
                            stream.pause();
                        }
                    }
                    "PlayPause" => {
                        if let Some(stream) = stream {
                            if stream.is_playing() {
                                stream.pause();
                            } else {
                                stream.play();
                            }
                        }
                    }
                    "Seek" => {
                        if let Some(stream) = stream {
                            let offset = params.child_get::<i64>(0);
                            stream.seek(stream.timestamp().saturating_add(offset));
                        }
                    }
                    "SetPosition" => {
                        if let Some(stream) = stream {
                            let position = params.child_get::<i64>(1);
                            stream.seek(position);
                        }
                    }
                    "OpenUri" => {}
                    _ => {}
                }
                let _keep_alive = (&active, &player_connection);
                invocation.return_value(Some(&().to_variant()));
            },
        )
        .property(move |_conn, _sender, _path, _iface, property| {
            let stream_guard = query_stream.borrow();
            let stream = stream_guard.as_ref();
            let playing = stream.is_some_and(|stream| stream.is_playing());
            let video = query_active.borrow().clone();
            match property {
                "PlaybackStatus" => (if playing {
                    "Playing"
                } else if video.is_some() {
                    "Paused"
                } else {
                    "Stopped"
                })
                .to_variant(),
                "LoopStatus" => "None".to_variant(),
                "Rate" | "MinimumRate" | "MaximumRate" => 1.0f64.to_variant(),
                "Shuffle" => false.to_variant(),
                "Volume" => 1.0f64.to_variant(),
                "Position" => stream
                    .map(|stream| stream.timestamp())
                    .unwrap_or_default()
                    .to_variant(),
                "CanGoNext" | "CanGoPrevious" | "CanPlay" | "CanPause" | "CanSeek"
                | "CanControl" => true.to_variant(),
                "Metadata" => mpris_metadata(stream, &query_active),
                _ => "".to_variant(),
            }
        })
        .set_property(|_conn, _sender, _path, _iface, property, _value| property == "Volume")
        .build()
        .ok()?;
    Some(std::rc::Rc::new(MprisService {
        connection,
        stream: stream.clone(),
        active_video: active_video.clone(),
        _registrations: vec![root_id, player_id],
    }))
}

#[cfg(feature = "gtk-ui")]
fn mpris_metadata(
    stream: Option<&gtk4::MediaFile>,
    active_video: &std::rc::Rc<std::cell::RefCell<Option<loops_core::Video>>>,
) -> glib::Variant {
    use gtk4::prelude::*;
    let video = active_video.borrow().clone();
    let dict = glib::VariantDict::new(None);
    let track = video
        .as_ref()
        .map(|item| {
            format!(
                "/org/mpris/MediaPlayer2/Track/vid_{}",
                item.id
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                    .collect::<String>()
            )
        })
        .unwrap_or_else(|| "/org/mpris/MediaPlayer2/Track/NoTrack".to_owned());
    if let Ok(track_id) = glib::variant::ObjectPath::try_from(track) {
        dict.insert("mpris:trackid", track_id);
    }
    if let Some(video) = video {
        dict.insert(
            "xesam:title",
            if video.caption.is_empty() {
                "Loops video"
            } else {
                &video.caption
            },
        );
        dict.insert("xesam:artist", vec![video.author_name]);
        dict.insert("xesam:album", "Loops");
        if let Some(url) = video.video_url {
            dict.insert("xesam:url", url);
        }
        if let Some(thumb) = video.thumbnail.filter(|t| !t.is_empty()) {
            dict.insert("mpris:artUrl", thumb);
        }
        if let Some(stream) = stream {
            if stream.duration() > 0 {
                dict.insert("mpris:length", stream.duration());
            }
        }
    }
    dict.end()
}

#[cfg(feature = "gtk-ui")]
enum OAuthEvent {
    OpenUrl(String),
    Finished(Result<loops_core::Session, String>),
}

#[cfg(feature = "gtk-ui")]
struct FeedEvent {
    scope: loops_core::api::FeedScope,
    request_id: u64,
    append: bool,
    result: Result<loops_core::api::FeedPage, String>,
}

#[cfg(feature = "gtk-ui")]
enum CommentEvent {
    CommentsLoaded(String, Result<Vec<loops_core::Comment>, String>),
    PostFinished(Result<(), String>),
    ActionStatus(String),
    TranslationFinished(
        String,
        String,
        Result<loops_core::translation::TranslationResult, String>,
    ),
}

#[cfg(feature = "gtk-ui")]
enum NotificationEvent {
    Loaded(String, Result<Vec<loops_core::Notification>, String>),
    Marked(String, Result<(), String>),
}

#[cfg(feature = "gtk-ui")]
struct NotificationPollEvent(Result<(u64, Vec<loops_core::Notification>), String>);

#[cfg(feature = "gtk-ui")]
enum PrivacyUiEvent {
    Loaded(Result<loops_core::api::PrivacyDetails, String>),
    Reload(loops_core::Session),
    Failed(String),
}

#[cfg(feature = "gtk-ui")]
struct SearchEvent(Result<loops_core::api::SearchResults, String>);

#[cfg(feature = "gtk-ui")]
struct ProfileEvent(Result<loops_core::api::ProfileData, String>);

#[derive(Default)]
struct ProfilePagination {
    account_id: Option<String>,
    cursors: std::collections::HashMap<String, Option<String>>,
    loading: bool,
    is_self: bool,
}

struct ProfilePageEvent {
    account_id: Option<String>,
    tab: String,
    result: Result<loops_core::api::FeedPage, String>,
}

#[allow(dead_code)]
struct ProfileThumbnailEvent {
    video_id: String,
    path: Result<std::path::PathBuf, String>,
}

#[cfg(feature = "gtk-ui")]
struct ExploreDataEvent(Result<loops_core::api::ExploreData, String>);

#[cfg(feature = "gtk-ui")]
struct ExploreFeedEvent {
    tag: Option<String>,
    append: bool,
    result: Result<loops_core::api::FeedPage, String>,
}

#[cfg(feature = "gtk-ui")]
struct RelationsEvent(bool, Result<Vec<loops_core::Account>, String>);

#[cfg(feature = "gtk-ui")]
struct RelationFollowEvent(String, Result<(), String>);

#[cfg(feature = "gtk-ui")]
enum DirectMessageEvent {
    Conversations(
        String,
        Result<Vec<loops_core::api::DirectConversation>, String>,
    ),
    Contacts(String, Result<Vec<loops_core::Account>, String>),
    OpenConversation(loops_core::api::DirectConversation),
    ChatLoaded(String, Result<Vec<loops_core::api::DirectMessage>, String>),
    Error(String),
}

#[cfg(feature = "gtk-ui")]
struct UploadEvent(Result<(), String>);

#[cfg(feature = "gtk-ui")]
struct StudioEvent(Result<loops_core::api::AnalyticsSeries, String>);

#[cfg(feature = "gtk-ui")]
enum ProfileEditEvent {
    Saved(Result<loops_core::Account, String>),
    ImageUploaded(Result<(), String>),
    LinksLoaded(Result<Vec<(String, String)>, String>),
}

#[cfg(feature = "gtk-ui")]
enum PlaylistUiEvent {
    Loaded(Result<Vec<loops_core::api::Playlist>, String>),
    Changed(Result<(), String>),
}

#[cfg(feature = "gtk-ui")]
struct GifSearchEvent(String, Result<Vec<serde_json::Value>, String>);

fn collect_comment_media_urls(value: &serde_json::Value, output: &mut Vec<(String, String)>) {
    match value {
        serde_json::Value::String(text)
            if text.starts_with("https://") || text.starts_with("http://") =>
        {
            if !output.iter().any(|(url, _)| url == text) {
                output.push((text.clone(), String::new()));
            }
        }
        serde_json::Value::Object(object) => {
            let mime = object
                .get("mime")
                .or_else(|| object.get("content_type"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_owned();
            for (key, child) in object {
                if let Some(url) = child
                    .as_str()
                    .filter(|url| url.starts_with("https://") || url.starts_with("http://"))
                {
                    if !output.iter().any(|(existing, _)| existing == url) {
                        output.push((
                            url.to_owned(),
                            if mime.starts_with("video/")
                                || key.eq_ignore_ascii_case("mp4")
                                || key.eq_ignore_ascii_case("webm")
                            {
                                if mime.is_empty() {
                                    format!("video/{key}")
                                } else {
                                    mime.clone()
                                }
                            } else {
                                mime.clone()
                            },
                        ));
                    }
                } else {
                    collect_comment_media_urls(child, output);
                }
            }
        }
        serde_json::Value::Array(items) => {
            for child in items {
                collect_comment_media_urls(child, output);
            }
        }
        _ => {}
    }
}

#[cfg(feature = "gtk-ui")]
fn load_image_async<F: FnOnce(std::path::PathBuf) + 'static>(url: String, key: String, on_success: F) {
    let (tx, rx) = std::sync::mpsc::channel::<std::path::PathBuf>();
    std::thread::spawn(move || {
        if let Ok(path) = loops_core::api::cache_image(&url, &key) {
            let _ = tx.send(path);
        }
    });
    let mut on_success = Some(on_success);
    glib::timeout_add_local(std::time::Duration::from_millis(50), move || {
        match rx.try_recv() {
            Ok(path) => {
                if let Some(cb) = on_success.take() {
                    cb(path);
                }
                glib::ControlFlow::Break
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => glib::ControlFlow::Break,
        }
    });
}

#[cfg(feature = "gtk-ui")]
fn load_media_async<F: FnOnce(std::path::PathBuf) + 'static>(url: String, key: String, on_success: F) {
    let (tx, rx) = std::sync::mpsc::channel::<std::path::PathBuf>();
    std::thread::spawn(move || {
        if let Ok(path) = loops_core::api::cache_media(&url, &key) {
            let _ = tx.send(path);
        }
    });
    let mut on_success = Some(on_success);
    glib::timeout_add_local(std::time::Duration::from_millis(50), move || {
        match rx.try_recv() {
            Ok(path) => {
                if let Some(cb) = on_success.take() {
                    cb(path);
                }
                glib::ControlFlow::Break
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => glib::ControlFlow::Break,
        }
    });
}

#[cfg(feature = "gtk-ui")]
fn format_views(count: u64) -> String {
    if count >= 1_000_000 {
        format!("{:.1}M", count as f64 / 1_000_000.0)
    } else if count >= 1_000 {
        format!("{}K", count / 1_000)
    } else {
        count.to_string()
    }
}

#[cfg(feature = "gtk-ui")]
fn format_duration(secs: u64) -> String {
    if secs == 0 {
        String::new()
    } else {
        format!("{}:{:02}", secs / 60, secs % 60)
    }
}

#[cfg(feature = "gtk-ui")]
fn create_video_grid_card(
    video: &loops_core::Video,
    feed_videos: &std::rc::Rc<std::cell::RefCell<Vec<loops_core::Video>>>,
    feed_index: &std::rc::Rc<std::cell::Cell<usize>>,
    renderer: &std::rc::Rc<dyn Fn(usize)>,
    stack: &gtk4::Stack,
) -> gtk4::Button {
    use gtk4::prelude::*;

    let card = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    card.set_size_request(155, -1);
    card.set_margin_start(2);
    card.set_margin_end(2);

    let overlay = gtk4::Overlay::new();
    let picture = gtk4::Picture::new();
    picture.set_size_request(155, 180);
    picture.set_can_shrink(true);
    picture.set_keep_aspect_ratio(true);
    picture.add_css_class("profile-video-thumb");
    overlay.set_child(Some(&picture));

    let play_icon = gtk4::Image::from_icon_name("media-playback-start-symbolic");
    play_icon.set_pixel_size(28);
    play_icon.set_halign(gtk4::Align::Center);
    play_icon.set_valign(gtk4::Align::Center);
    play_icon.add_css_class("video-play-overlay-icon");
    overlay.add_overlay(&play_icon);

    let dur_str = format_duration(video.duration);
    if !dur_str.is_empty() {
        let dur_lbl = gtk4::Label::new(Some(&dur_str));
        dur_lbl.add_css_class("video-duration-badge");
        dur_lbl.set_halign(gtk4::Align::End);
        dur_lbl.set_valign(gtk4::Align::End);
        dur_lbl.set_margin_end(6);
        dur_lbl.set_margin_bottom(6);
        overlay.add_overlay(&dur_lbl);
    }

    let aspect_frame = gtk4::AspectFrame::new(0.5, 0.5, 1.0, false);
    aspect_frame.set_child(Some(&overlay));
    card.append(&aspect_frame);

    let cap_text = if video.caption.is_empty() {
        if video.author_name.is_empty() {
            "Vídeo sem descrição"
        } else {
            &video.author_name
        }
    } else {
        &video.caption
    };
    let cap_lbl = gtk4::Label::new(Some(cap_text));
    cap_lbl.set_halign(gtk4::Align::Center);
    cap_lbl.set_justify(gtk4::Justification::Center);
    cap_lbl.set_max_width_chars(22);
    cap_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    cap_lbl.add_css_class("video-grid-title");
    card.append(&cap_lbl);

    let stats_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    stats_box.set_halign(gtk4::Align::Center);

    let views_lbl = gtk4::Label::new(Some(&format!("▶ {}", format_views(video.views_count))));
    views_lbl.add_css_class("video-grid-views");
    stats_box.append(&views_lbl);

    let likes_lbl = gtk4::Label::new(Some(&format!("♥ {}", format_views(video.likes_count))));
    likes_lbl.add_css_class("video-grid-views");
    stats_box.append(&likes_lbl);

    let comments_lbl = gtk4::Label::new(Some(&format!("💬 {}", format_views(video.comments_count))));
    comments_lbl.add_css_class("video-grid-views");
    stats_box.append(&comments_lbl);

    card.append(&stats_box);

    let button = gtk4::Button::new();
    button.add_css_class("flat");
    button.add_css_class("video-grid-btn");
    button.set_child(Some(&card));

    if let Some(url) = video.thumbnail.clone() {
        let pic = picture.clone();
        let key = format!("thumb_{}", video.id);
        load_image_async(url, key, move |path| {
            pic.set_file(Some(&gio::File::for_path(&path)));
        });
    }

    let item = video.clone();
    let feed_videos = feed_videos.clone();
    let index = feed_index.clone();
    let renderer = renderer.clone();
    let stack = stack.clone();
    button.connect_clicked(move |_| {
        *feed_videos.borrow_mut() = vec![item.clone()];
        index.set(0);
        renderer(0);
        stack.set_visible_child_name("Home");
    });

    button
}

#[cfg(feature = "gtk-ui")]
fn make_avatar(url: Option<&str>, size: i32) -> gtk4::Widget {
    use gtk4::prelude::*;
    let frame = gtk4::AspectFrame::new(0.5, 0.5, 1.0, false);
    frame.set_size_request(size, size);
    frame.set_halign(gtk4::Align::Center);
    frame.set_valign(gtk4::Align::Center);
    frame.set_hexpand(false);
    frame.set_vexpand(false);
    frame.set_overflow(gtk4::Overflow::Hidden);
    frame.add_css_class("avatar-circle");

    let overlay = gtk4::Overlay::new();
    let fallback = gtk4::Image::from_icon_name("avatar-default-symbolic");
    fallback.set_pixel_size((size - 8).max(16));
    fallback.set_halign(gtk4::Align::Center);
    fallback.set_valign(gtk4::Align::Center);
    fallback.add_css_class("dim-label");
    overlay.set_child(Some(&fallback));

    if let Some(url_str) = url.filter(|s| !s.trim().is_empty()) {
        let pic = gtk4::Picture::new();
        pic.set_size_request(size, size);
        pic.set_can_shrink(true);
        pic.set_keep_aspect_ratio(true);
        pic.set_hexpand(true);
        pic.set_vexpand(true);
        pic.set_visible(false);
        let p = pic.clone();
        let fb = fallback.clone();
        let u = url_str.to_owned();
        load_image_async(u.clone(), format!("avatar_{size}_{u}"), move |path| {
            p.set_file(Some(&gio::File::for_path(&path)));
            p.set_visible(true);
            fb.set_visible(false);
        });
        overlay.add_overlay(&pic);
    }
    frame.set_child(Some(&overlay));

    frame.upcast()
}
