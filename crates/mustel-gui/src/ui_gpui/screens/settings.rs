//! Tela **Settings** (6 categorias) no backend GPUI.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Instant;

use gpui::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::checkbox::Checkbox;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::tab::{Tab, TabBar};
use gpui_component::{ActiveTheme as _, Sizable as _};
use mustel_core::config::model::{
    AI_TEMPERATURE_RANGE, AiPrefs, AiProfile, DEFAULT_READ_ONLY_QUERIES, GuiPrefs, GuiTheme,
    MAX_FONT_SCALE, MAX_PAGE_SIZE, MIN_FONT_SCALE, MIN_PAGE_SIZE, SelectionListPrefs,
};

use crate::desktop;
use crate::request::{JobResult, Request};
use crate::state::fonts_choice::{Chosen, EMBEDDED_MONO, EMBEDDED_PROPORTIONAL, clamp_scale};
use crate::state::navigation::SettingsCategory;
use crate::ui_gpui::about::AboutView;
use crate::ui_gpui::bridge::AppModel;
use crate::ui_gpui::fonts;
use crate::ui_gpui::icons::{AppIcon, icon};
use crate::ui_gpui::screens::activity::ActivityView;
use crate::ui_gpui::theme;
use crate::ui_gpui::widgets::search_combo::{
    ComboAction, ComboItem, SearchComboModel, SearchComboView,
};
use crate::ui_gpui::widgets::test_button::{TestPhase, test_button};

const THEME_OPTIONS: [(AppIcon, GuiTheme, &str); 3] = [
    (AppIcon::ThemeSystem, GuiTheme::System, "System"),
    (AppIcon::ThemeLight, GuiTheme::Light, "Light"),
    (AppIcon::ThemeDark, GuiTheme::Dark, "Dark"),
];

const SCALE_PRESETS: [f32; 4] = [0.85, 1.0, 1.15, 1.25];

/// Rascunho de formulário para criação/edição de perfil de IA.
#[derive(Debug, Clone, Default)]
pub struct AiProfileDraft {
    /// Identificador original quando em edição (`None` = novo perfil).
    pub original: Option<String>,
    /// Nome exibido ao usuário.
    pub name: String,
    /// URL base do provedor.
    pub base_url: String,
    /// Nome do modelo.
    pub model: String,
    /// Temperatura como texto.
    pub temperature: String,
    /// Chave de API (enviada somente ao cofre).
    pub api_key: String,
}

/// Estado puro da aba **Settings**.
#[derive(Debug, Clone, Default)]
pub struct SettingsModel {
    /// Preferências de fonte e escala em edição.
    pub chosen: Chosen,
    /// Tema selecionado.
    pub theme: GuiTheme,
    /// Paginação da lista de bancos.
    pub selection_list: SelectionListPrefs,
    /// Trava de modo somente leitura para execução de queries.
    pub read_only: bool,
    /// Perfis de provedores de IA configurados.
    pub ai_profiles: Vec<AiProfile>,
    /// Identificador do perfil ativo.
    pub ai_active: String,
    /// Perfil armado para confirmação de remoção.
    pub ai_confirming_remove: Option<String>,
    /// Último recado da seção de IA.
    pub ai_message: Option<String>,
    /// Aviso relacionado à abertura do `mustel.jsonc`.
    pub config_hint: Option<String>,
}

impl SettingsModel {
    /// Constrói o modelo a partir das preferências persistidas.
    pub fn from_prefs(prefs: &GuiPrefs) -> Self {
        Self {
            chosen: Chosen::from_prefs(Some(prefs)),
            theme: prefs.theme,
            selection_list: prefs.selection_list.clone(),
            read_only: prefs.read_only_queries,
            ai_profiles: prefs.ai.profiles.clone(),
            ai_active: prefs.ai.active_profile.clone(),
            ai_confirming_remove: None,
            ai_message: None,
            config_hint: None,
        }
    }

    /// Restaura apenas aparência (tema e fontes) preservando `read_only`, paginação e perfis.
    pub fn restore_defaults(&mut self) {
        self.chosen = Chosen::default();
        self.theme = GuiTheme::System;
    }

    /// Converte o estado de edição em [`GuiPrefs`] preservando todas as preferências desta aba.
    pub fn to_prefs(&self) -> GuiPrefs {
        let mut prefs = GuiPrefs {
            theme: self.theme,
            selection_list: self.selection_list.clone(),
            read_only_queries: self.read_only,
            ai: AiPrefs {
                profiles: self.ai_profiles.clone(),
                active_profile: self.ai_active.clone(),
            },
            ..GuiPrefs::default()
        };
        self.chosen.apply_to(&mut prefs);
        prefs
    }
}

/// Gera um identificador estável a partir do nome, dobrando acentos e evitando colisões.
pub fn slug(name: &str, existing: &[AiProfile]) -> String {
    let base: String = name
        .chars()
        .map(|c| match c {
            'a'..='z' | '0'..='9' => c,
            'A'..='Z' => c.to_ascii_lowercase(),
            'á' | 'à' | 'â' | 'ã' | 'ä' | 'Á' | 'À' | 'Â' | 'Ã' | 'Ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' | 'É' | 'È' | 'Ê' | 'Ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' | 'Í' | 'Ì' | 'Î' | 'Ï' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' | 'Ó' | 'Ò' | 'Ô' | 'Õ' | 'Ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' | 'Ú' | 'Ù' | 'Û' | 'Ü' => 'u',
            'ç' | 'Ç' => 'c',
            'ñ' | 'Ñ' => 'n',
            _ => '-',
        })
        .collect();
    let base = base.trim_matches('-').to_string();
    let base = if base.is_empty() {
        "profile".to_string()
    } else {
        base
    };

    if !existing.iter().any(|profile| profile.id == base) {
        return base;
    }
    for suffix in 2.. {
        let candidate = format!("{base}-{suffix}");
        if !existing.iter().any(|profile| profile.id == candidate) {
            return candidate;
        }
    }
    base
}

/// Valida os campos do formulário de IA e produz o [`AiProfile`] final.
pub fn validate_ai_draft(
    draft: &AiProfileDraft,
    existing: &[AiProfile],
) -> Result<AiProfile, String> {
    let name = draft.name.trim();
    if name.is_empty() {
        return Err("The profile needs a name.".to_string());
    }
    let base_url = draft.base_url.trim();
    let model = draft.model.trim();
    if base_url.is_empty() || model.is_empty() {
        return Err("The profile needs a base URL and a model.".to_string());
    }
    mustel_core::usecases::ai::validate_base_url(base_url).map_err(|error| error.to_string())?;

    let default_temp = AiProfile::default().temperature;
    let temperature = draft
        .temperature
        .trim()
        .parse::<f32>()
        .unwrap_or(default_temp)
        .clamp(*AI_TEMPERATURE_RANGE.start(), *AI_TEMPERATURE_RANGE.end());

    let id = draft
        .original
        .clone()
        .unwrap_or_else(|| slug(name, existing));

    Ok(AiProfile {
        id,
        name: name.to_string(),
        base_url: base_url.to_string(),
        model: model.to_string(),
        temperature,
    })
}

/// Mensagem exibida quando o arquivo `mustel.jsonc` ainda não existe no disco.
pub fn config_open_hint(path: &Path) -> Option<String> {
    if path.is_file() {
        return None;
    }
    Some(format!(
        "{} does not exist yet — change a setting to save it.",
        path.file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| path.display().to_string())
    ))
}

fn category_icon(category: SettingsCategory) -> AppIcon {
    match category {
        SettingsCategory::Appearance => AppIcon::ThemeLight,
        SettingsCategory::DatabaseList => AppIcon::List,
        SettingsCategory::Query => AppIcon::LockClosed,
        SettingsCategory::AiProfiles => AppIcon::Sparkles,
        SettingsCategory::Activity => AppIcon::Magnifier,
        SettingsCategory::About => AppIcon::Info,
    }
}

fn ai_has_key(profile_id: &str) -> bool {
    mustel_core::usecases::ai::ai_key(
        &mustel_core::credentials::SystemKeyring::with_service(
            mustel_core::usecases::ai::AI_SERVICE_NAME,
        ),
        profile_id,
    )
    .map(|key| key.is_some())
    .unwrap_or(false)
}

/// View GPUI da aba **Settings** (todas as 6 categorias).
pub struct SettingsView {
    model: Entity<AppModel>,
    about_view: Entity<AboutView>,
    activity_view: Entity<ActivityView>,
    state: SettingsModel,
    families: Option<Vec<String>>,
    ui_font_combo: Option<Entity<SearchComboView>>,
    editor_font_combo: Option<Entity<SearchComboView>>,
    page_size_input: Entity<InputState>,
    ai_form_open: Option<Option<String>>,
    ai_name_input: Entity<InputState>,
    ai_url_input: Entity<InputState>,
    ai_model_input: Entity<InputState>,
    ai_temp_input: Entity<InputState>,
    ai_key_input: Entity<InputState>,
    ai_key_present: bool,
    ai_test_phases: BTreeMap<String, TestPhase>,
    last_seen_revision: u64,
    _subs: Vec<Subscription>,
}

impl SettingsView {
    /// Cria a view ligada ao [`AppModel`] e reutilizando [`AboutView`].
    pub fn new(
        model: Entity<AppModel>,
        about_view: Entity<AboutView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let activity_view = cx.new(|cx| ActivityView::new(model.clone(), window, cx));
        let prefs = model.read(cx).prefs.clone();
        let state = SettingsModel::from_prefs(&prefs);

        let page_size_input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(state.selection_list.clamped_page_size().to_string())
        });
        let page_sub = cx.subscribe(&page_size_input, |this, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change)
                && let Ok(parsed) = input.read(cx).value().trim().parse::<usize>()
            {
                let clamped = parsed.clamp(MIN_PAGE_SIZE, MAX_PAGE_SIZE);
                if this.state.selection_list.page_size != clamped {
                    this.state.selection_list.page_size = clamped;
                    this.commit_prefs(cx);
                }
            }
        });

        let ai_name_input = cx.new(|cx| InputState::new(window, cx).placeholder("Profile name"));
        let ai_url_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("https://api.openai.com/v1"));
        let ai_model_input = cx.new(|cx| InputState::new(window, cx).placeholder("gpt-4.1-mini"));
        let ai_temp_input = cx.new(|cx| InputState::new(window, cx).placeholder("0.1"));
        let ai_key_input = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("paste the API key")
        });

        let last_seen_revision = model.read(cx).result_revision;
        let observer = cx.observe(&model, |this, model, cx| {
            let (rev, last) = {
                let m = model.read(cx);
                (m.result_revision, m.last_result.clone())
            };
            if rev != this.last_seen_revision {
                this.last_seen_revision = rev;
                if let Some(JobResult::AiTested { profile, result }) = last {
                    this.ai_test_phases.insert(
                        profile,
                        TestPhase::Done {
                            ok: result.is_ok(),
                            finished_at: Instant::now(),
                        },
                    );
                }
                cx.notify();
            }
        });

        Self {
            model,
            about_view,
            activity_view,
            state,
            families: None,
            ui_font_combo: None,
            editor_font_combo: None,
            page_size_input,
            ai_form_open: None,
            ai_name_input,
            ai_url_input,
            ai_model_input,
            ai_temp_input,
            ai_key_input,
            ai_key_present: false,
            ai_test_phases: BTreeMap::new(),
            last_seen_revision,
            _subs: vec![page_sub, observer],
        }
    }

    fn ensure_font_combos(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.families.is_none() {
            self.families = Some(fonts::system_families(cx));
        }
        let families = self.families.clone().unwrap_or_default();

        if self.ui_font_combo.is_none() {
            let items = font_combo_items(
                EMBEDDED_PROPORTIONAL,
                self.state.chosen.interface.as_deref(),
                &families,
            );
            let shown = self
                .state
                .chosen
                .interface
                .clone()
                .unwrap_or_else(|| EMBEDDED_PROPORTIONAL.to_string());
            let view_handle = cx.entity();
            let items_for_cb: Vec<String> = items.iter().map(|item| item.text.clone()).collect();
            let combo = cx.new(|cx| {
                SearchComboView::new(
                    "settings-ui-font",
                    shown,
                    SearchComboModel::new(items, false),
                    move |action, _window, cx| {
                        if let ComboAction::Selected(idx) = action
                            && let Some(picked) = items_for_cb.get(idx).cloned()
                        {
                            view_handle.update(cx, |this, cx| {
                                this.state.chosen.interface = if picked == EMBEDDED_PROPORTIONAL {
                                    None
                                } else {
                                    Some(picked)
                                };
                                this.commit_prefs(cx);
                            });
                        }
                    },
                    window,
                    cx,
                )
            });
            self.ui_font_combo = Some(combo);
        }

        if self.editor_font_combo.is_none() {
            let items = font_combo_items(
                EMBEDDED_MONO,
                self.state.chosen.editor.as_deref(),
                &families,
            );
            let shown = self
                .state
                .chosen
                .editor
                .clone()
                .unwrap_or_else(|| EMBEDDED_MONO.to_string());
            let view_handle = cx.entity();
            let items_for_cb: Vec<String> = items.iter().map(|item| item.text.clone()).collect();
            let combo = cx.new(|cx| {
                SearchComboView::new(
                    "settings-editor-font",
                    shown,
                    SearchComboModel::new(items, false),
                    move |action, _window, cx| {
                        if let ComboAction::Selected(idx) = action
                            && let Some(picked) = items_for_cb.get(idx).cloned()
                        {
                            view_handle.update(cx, |this, cx| {
                                this.state.chosen.editor = if picked == EMBEDDED_MONO {
                                    None
                                } else {
                                    Some(picked)
                                };
                                this.commit_prefs(cx);
                            });
                        }
                    },
                    window,
                    cx,
                )
            });
            self.editor_font_combo = Some(combo);
        }
    }

    fn sync_font_combo_labels(&self, cx: &mut Context<Self>) {
        if let Some(families) = &self.families {
            if let Some(combo) = &self.ui_font_combo {
                let shown = self
                    .state
                    .chosen
                    .interface
                    .clone()
                    .unwrap_or_else(|| EMBEDDED_PROPORTIONAL.to_string());
                let items = font_combo_items(
                    EMBEDDED_PROPORTIONAL,
                    self.state.chosen.interface.as_deref(),
                    families,
                );
                combo.update(cx, |view, cx| {
                    view.sync(shown, items);
                    cx.notify();
                });
            }
            if let Some(combo) = &self.editor_font_combo {
                let shown = self
                    .state
                    .chosen
                    .editor
                    .clone()
                    .unwrap_or_else(|| EMBEDDED_MONO.to_string());
                let items =
                    font_combo_items(EMBEDDED_MONO, self.state.chosen.editor.as_deref(), families);
                combo.update(cx, |view, cx| {
                    view.sync(shown, items);
                    cx.notify();
                });
            }
        }
    }

    fn commit_prefs(&mut self, cx: &mut Context<Self>) {
        let prefs = self.state.to_prefs();
        self.sync_font_combo_labels(cx);
        self.model.update(cx, |model, cx| {
            model.dispatch(Request::SaveGuiPrefs(prefs), cx);
        });
        cx.notify();
    }

    fn open_config_file(&mut self, cx: &mut Context<Self>) {
        let Some(path) = mustel_core::config::paths::config_file_path() else {
            self.state.config_hint = Some("The system has no config directory.".to_string());
            cx.notify();
            return;
        };
        match config_open_hint(&path) {
            Some(hint) => self.state.config_hint = Some(hint),
            None => {
                self.state.config_hint = desktop::open_file(&path)
                    .err()
                    .map(|error| format!("Could not open {}: {error}", path.display()));
            }
        }
        cx.notify();
    }

    fn render_appearance(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.ensure_font_combos(window, cx);
        let muted = cx.theme().muted_foreground;
        let warning = theme::warning_color(cx);
        let font_warning = self.model.read(cx).font_warning.clone();

        let selected_theme_idx = THEME_OPTIONS
            .iter()
            .position(|(_, t, _)| *t == self.state.theme)
            .unwrap_or(0);
        let view_handle = cx.entity();

        let mut scale_buttons = div().flex().flex_wrap().items_center().gap_2();
        scale_buttons = scale_buttons.child(
            Button::new("scale-dec")
                .outline()
                .compact()
                .label("-")
                .on_click(cx.listener(|this, _event, _window, cx| {
                    this.state.chosen.scale = clamp_scale(this.state.chosen.scale - 0.05);
                    this.commit_prefs(cx);
                })),
        );
        scale_buttons = scale_buttons.child(
            div()
                .w(px(56.))
                .text_sm()
                .child(format!("{:.2}x", self.state.chosen.scale)),
        );
        scale_buttons = scale_buttons.child(
            Button::new("scale-inc")
                .outline()
                .compact()
                .label("+")
                .on_click(cx.listener(|this, _event, _window, cx| {
                    this.state.chosen.scale = clamp_scale(this.state.chosen.scale + 0.05);
                    this.commit_prefs(cx);
                })),
        );
        for preset in SCALE_PRESETS {
            let active = (self.state.chosen.scale - preset).abs() < 0.01;
            let btn = Button::new(SharedString::from(format!("scale-preset-{preset}")))
                .compact()
                .label(format!("{preset:.2}x"))
                .on_click(cx.listener(move |this, _event, _window, cx| {
                    this.state.chosen.scale = clamp_scale(preset);
                    this.commit_prefs(cx);
                }));
            scale_buttons = scale_buttons.child(if active { btn.primary() } else { btn.outline() });
        }

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_sm().child("Theme"))
                    .child(
                        TabBar::new("settings-theme-seg")
                            .segmented()
                            .selected_index(selected_theme_idx)
                            .child(
                                Tab::new()
                                    .prefix(icon(THEME_OPTIONS[0].0))
                                    .label(THEME_OPTIONS[0].2),
                            )
                            .child(
                                Tab::new()
                                    .prefix(icon(THEME_OPTIONS[1].0))
                                    .label(THEME_OPTIONS[1].2),
                            )
                            .child(
                                Tab::new()
                                    .prefix(icon(THEME_OPTIONS[2].0))
                                    .label(THEME_OPTIONS[2].2),
                            )
                            .on_click(move |index, _window, cx| {
                                let picked = THEME_OPTIONS
                                    .get(*index)
                                    .map(|(_, theme, _)| *theme)
                                    .unwrap_or(GuiTheme::System);
                                view_handle.update(cx, |this, cx| {
                                    if this.state.theme != picked {
                                        this.state.theme = picked;
                                        this.commit_prefs(cx);
                                    }
                                });
                            }),
                    )
                    .child(
                        div().text_xs().text_color(muted).child(
                            "Follow system uses the operating system's light or dark setting.",
                        ),
                    ),
            )
            .when_some(self.ui_font_combo.clone(), |this, combo| {
                this.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().text_sm().child("Interface font"))
                        .child(combo),
                )
            })
            .when_some(self.editor_font_combo.clone(), |this, combo| {
                this.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().text_sm().child("Editor font"))
                        .child(combo),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_sm().child("Text size"))
                    .child(scale_buttons)
                    .child(div().text_xs().text_color(muted).child(format!(
                        "Between {MIN_FONT_SCALE:.2}x and {MAX_FONT_SCALE:.2}x."
                    ))),
            )
            .child(
                div().flex().items_center().gap_2().child(
                    Button::new("settings-restore-defaults")
                        .outline()
                        .label("Restore defaults")
                        .on_click(cx.listener(|this, _event, _window, cx| {
                            this.state.restore_defaults();
                            this.commit_prefs(cx);
                        })),
                ),
            )
            .when_some(font_warning, |this, message| {
                this.child(div().text_xs().text_color(warning).child(message))
            })
    }

    fn render_database_list(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let paginate = self.state.selection_list.paginate;
        let size = self.state.selection_list.clamped_page_size();

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                Checkbox::new("settings-paginate")
                    .checked(paginate)
                    .label("Paginate the database list")
                    .on_change(cx.listener(|this, checked: &bool, _window, cx| {
                        this.state.selection_list.paginate = *checked;
                        this.commit_prefs(cx);
                    })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().text_sm().child("Page size"))
                    .child(
                        Button::new("page-dec")
                            .outline()
                            .compact()
                            .label("-50")
                            .on_click(cx.listener(|this, _event, window, cx| {
                                let next = this
                                    .state
                                    .selection_list
                                    .clamped_page_size()
                                    .saturating_sub(50)
                                    .clamp(MIN_PAGE_SIZE, MAX_PAGE_SIZE);
                                this.state.selection_list.page_size = next;
                                this.page_size_input
                                    .update(cx, |i, cx| i.set_value(next.to_string(), window, cx));
                                this.commit_prefs(cx);
                            })),
                    )
                    .child(
                        div()
                            .w(px(100.))
                            .child(Input::new(&self.page_size_input).small()),
                    )
                    .child(
                        Button::new("page-inc")
                            .outline()
                            .compact()
                            .label("+50")
                            .on_click(cx.listener(|this, _event, window, cx| {
                                let next = this
                                    .state
                                    .selection_list
                                    .clamped_page_size()
                                    .saturating_add(50)
                                    .clamp(MIN_PAGE_SIZE, MAX_PAGE_SIZE);
                                this.state.selection_list.page_size = next;
                                this.page_size_input
                                    .update(cx, |i, cx| i.set_value(next.to_string(), window, cx));
                                this.commit_prefs(cx);
                            })),
                    ),
            )
            .child(div().text_xs().text_color(muted).child(if paginate {
                format!("Showing {size} databases per page, with a button to load the next.")
            } else {
                "Off: every database in the filter is drawn at once.".to_string()
            }))
    }

    fn render_query_settings(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                Checkbox::new("settings-read-only")
                    .checked(self.state.read_only)
                    .label("Only run read-only queries")
                    .on_change(cx.listener(|this, checked: &bool, _window, cx| {
                        this.state.read_only = *checked;
                        this.commit_prefs(cx);
                    })),
            )
            .child(div().text_xs().text_color(muted).child(
                "On by default. Blocks queries that write. The PostgreSQL session is opened as read-only.",
            ))
    }

    fn render_ai_profiles(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let panel_bg = cx.theme().muted;
        let card_bg = cx.theme().background;

        let mut list = div().flex().flex_col().gap_2();
        for (index, profile) in self.state.ai_profiles.iter().enumerate() {
            let active = profile.id == self.state.ai_active;
            let confirming =
                self.state.ai_confirming_remove.as_deref() == Some(profile.id.as_str());
            let phase = self
                .ai_test_phases
                .get(&profile.id)
                .copied()
                .unwrap_or(TestPhase::Idle);

            let id_activate = profile.id.clone();
            let id_test = profile.id.clone();
            let id_remove = profile.id.clone();
            let profile_edit = profile.clone();

            list = list.child(
                div()
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .border_color(border)
                    .bg(card_bg)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(
                                Button::new(("ai-activate", index))
                                    .compact()
                                    .when(active, |b| b.primary())
                                    .when(!active, |b| b.outline())
                                    .label(if active { "Active" } else { "Use" })
                                    .on_click(cx.listener(move |this, _event, _window, cx| {
                                        this.state.ai_active = id_activate.clone();
                                        let profiles = this.state.ai_profiles.clone();
                                        let active_id = this.state.ai_active.clone();
                                        this.model.update(cx, |model, cx| {
                                            model.dispatch(
                                                Request::SaveAiProfiles {
                                                    profiles,
                                                    active: active_id,
                                                    key: None,
                                                },
                                                cx,
                                            );
                                        });
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_sm()
                                            .child(SharedString::from(profile.name.clone())),
                                    )
                                    .child(div().text_xs().text_color(muted).truncate().child(
                                        format!("{} · {}", profile.model, profile.base_url),
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(test_button(
                                ("ai-test", index),
                                "Test",
                                &phase,
                                cx.listener(move |this, _event, _window, cx| {
                                    this.ai_test_phases
                                        .insert(id_test.clone(), TestPhase::Running);
                                    this.model.update(cx, |model, cx| {
                                        model.dispatch(
                                            Request::TestAiProfile {
                                                profile: id_test.clone(),
                                            },
                                            cx,
                                        );
                                    });
                                    cx.notify();
                                }),
                            ))
                            .child(
                                Button::new(("ai-edit", index))
                                    .outline()
                                    .compact()
                                    .label("Edit")
                                    .on_click(cx.listener(move |this, _event, window, cx| {
                                        this.ai_key_present = ai_has_key(&profile_edit.id);
                                        this.ai_form_open = Some(Some(profile_edit.id.clone()));
                                        this.ai_name_input.update(cx, |i, cx| {
                                            i.set_value(profile_edit.name.clone(), window, cx);
                                        });
                                        this.ai_url_input.update(cx, |i, cx| {
                                            i.set_value(profile_edit.base_url.clone(), window, cx);
                                        });
                                        this.ai_model_input.update(cx, |i, cx| {
                                            i.set_value(profile_edit.model.clone(), window, cx);
                                        });
                                        this.ai_temp_input.update(cx, |i, cx| {
                                            i.set_value(
                                                format!(
                                                    "{:.2}",
                                                    profile_edit.clamped_temperature()
                                                ),
                                                window,
                                                cx,
                                            );
                                        });
                                        this.ai_key_input.update(cx, |i, cx| {
                                            i.set_value("", window, cx);
                                        });
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new(("ai-remove", index))
                                    .outline()
                                    .compact()
                                    .when(confirming, |b| b.danger())
                                    .label(if confirming {
                                        "Confirm remove"
                                    } else {
                                        "Remove"
                                    })
                                    .on_click(cx.listener(move |this, _event, _window, cx| {
                                        if this.state.ai_confirming_remove.as_deref()
                                            == Some(id_remove.as_str())
                                        {
                                            this.state.ai_confirming_remove = None;
                                            this.state
                                                .ai_profiles
                                                .retain(|entry| entry.id != id_remove);
                                            if this.state.ai_active == id_remove {
                                                this.state.ai_active = this
                                                    .state
                                                    .ai_profiles
                                                    .first()
                                                    .map(|entry| entry.id.clone())
                                                    .unwrap_or_default();
                                            }
                                            this.state.ai_message =
                                                Some("Profile removed.".to_string());
                                            let profiles = this.state.ai_profiles.clone();
                                            let active_id = this.state.ai_active.clone();
                                            let removed_id = id_remove.clone();
                                            this.model.update(cx, |model, cx| {
                                                model.dispatch(
                                                    Request::RemoveAiKey {
                                                        profile: removed_id,
                                                    },
                                                    cx,
                                                );
                                                model.dispatch(
                                                    Request::SaveAiProfiles {
                                                        profiles,
                                                        active: active_id,
                                                        key: None,
                                                    },
                                                    cx,
                                                );
                                            });
                                        } else {
                                            this.state.ai_confirming_remove =
                                                Some(id_remove.clone());
                                        }
                                        cx.notify();
                                    })),
                            ),
                    ),
            );
        }

        let form_box = self.ai_form_open.as_ref().map(|original| {
            let editing = original.is_some();
            div()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(border)
                .bg(panel_bg)
                .flex()
                .flex_col()
                .gap_2()
                .child(div().text_sm().child(if editing {
                    "Edit profile"
                } else {
                    "New profile"
                }))
                .child(labeled("Name", Input::new(&self.ai_name_input).small()))
                .child(labeled("Base URL", Input::new(&self.ai_url_input).small()))
                .child(labeled("Model", Input::new(&self.ai_model_input).small()))
                .child(labeled(
                    "Temperature",
                    Input::new(&self.ai_temp_input).small(),
                ))
                .child(labeled(
                    if self.ai_key_present {
                        "API key (stored in vault — type to replace)"
                    } else {
                        "API key (vault)"
                    },
                    Input::new(&self.ai_key_input).small(),
                ))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            Button::new("ai-save-profile")
                                .primary()
                                .label("Save profile")
                                .on_click(cx.listener(|this, _event, _window, cx| {
                                    let original = this.ai_form_open.clone().flatten();
                                    let draft = AiProfileDraft {
                                        original,
                                        name: this.ai_name_input.read(cx).value().to_string(),
                                        base_url: this.ai_url_input.read(cx).value().to_string(),
                                        model: this.ai_model_input.read(cx).value().to_string(),
                                        temperature: this
                                            .ai_temp_input
                                            .read(cx)
                                            .value()
                                            .to_string(),
                                        api_key: this.ai_key_input.read(cx).value().to_string(),
                                    };
                                    match validate_ai_draft(&draft, &this.state.ai_profiles) {
                                        Ok(profile) => {
                                            let key = {
                                                let trimmed = draft.api_key.trim();
                                                (!trimmed.is_empty()).then(|| {
                                                    (profile.id.clone(), trimmed.to_string())
                                                })
                                            };
                                            match this
                                                .state
                                                .ai_profiles
                                                .iter_mut()
                                                .find(|entry| entry.id == profile.id)
                                            {
                                                Some(existing) => *existing = profile.clone(),
                                                None => {
                                                    this.state.ai_profiles.push(profile.clone())
                                                }
                                            }
                                            if this.state.ai_active.is_empty() {
                                                this.state.ai_active = profile.id;
                                            }
                                            this.state.ai_message =
                                                Some("Profile saved.".to_string());
                                            this.ai_form_open = None;
                                            let profiles = this.state.ai_profiles.clone();
                                            let active_id = this.state.ai_active.clone();
                                            this.model.update(cx, |model, cx| {
                                                model.dispatch(
                                                    Request::SaveAiProfiles {
                                                        profiles,
                                                        active: active_id,
                                                        key,
                                                    },
                                                    cx,
                                                );
                                            });
                                        }
                                        Err(error) => {
                                            this.state.ai_message = Some(error);
                                        }
                                    }
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("ai-cancel-profile")
                                .outline()
                                .label("Cancel")
                                .on_click(cx.listener(|this, _event, _window, cx| {
                                    this.ai_form_open = None;
                                    cx.notify();
                                })),
                        ),
                )
        });

        div()
            .flex()
            .flex_col()
            .gap_3()
            .when_some(self.state.ai_message.clone(), |this, message| {
                this.child(div().text_xs().text_color(muted).child(message))
            })
            .child(list)
            .child(
                Button::new("ai-add-profile")
                    .primary()
                    .label("Add profile")
                    .on_click(cx.listener(|this, _event, window, cx| {
                        let default_profile = AiProfile::default();
                        this.ai_key_present = false;
                        this.ai_form_open = Some(None);
                        this.ai_name_input
                            .update(cx, |i, cx| i.set_value("", window, cx));
                        this.ai_url_input.update(cx, |i, cx| {
                            i.set_value(default_profile.base_url, window, cx);
                        });
                        this.ai_model_input
                            .update(cx, |i, cx| i.set_value("", window, cx));
                        this.ai_temp_input.update(cx, |i, cx| {
                            i.set_value(format!("{:.2}", default_profile.temperature), window, cx);
                        });
                        this.ai_key_input
                            .update(cx, |i, cx| i.set_value("", window, cx));
                        cx.notify();
                    })),
            )
            .when_some(form_box, |this, form| this.child(form))
    }
}

fn font_combo_items(embedded: &str, selected: Option<&str>, families: &[String]) -> Vec<ComboItem> {
    let active = selected.unwrap_or(embedded);
    let mut items = vec![ComboItem::new(embedded, active == embedded)];
    if !families.iter().any(|name| name == "Fira Code") {
        items.push(ComboItem::new("Fira Code", active == "Fira Code"));
    }
    for family in families {
        items.push(ComboItem::new(family.as_str(), active == family.as_str()));
    }
    items
}

fn labeled(label: &'static str, field: impl IntoElement) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(div().text_xs().child(label))
        .child(field)
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let category = self.model.read(cx).settings_category;
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let panel_bg = cx.theme().muted;

        let mut rail = div()
            .w(px(216.))
            .h_full()
            .border_r_1()
            .border_color(border)
            .bg(panel_bg)
            .p_3()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().text_xs().text_color(muted).mb_1().child("SETTINGS"));

        let active_bg = cx.theme().primary;
        let active_text = cx.theme().primary_foreground;
        let list_hover = cx.theme().list_hover;
        let fg = cx.theme().foreground;

        for item in SettingsCategory::ALL {
            let active = item == category;
            let row = div()
                .id(SharedString::from(format!("settings-cat-{}", item.label())))
                .w_full()
                .px_2p5()
                .py_1p5()
                .rounded_md()
                .flex()
                .items_center()
                .gap_2()
                .cursor_pointer()
                .text_sm()
                .text_color(if active { active_text } else { fg })
                .when(active, |this| this.bg(active_bg))
                .when(!active, |this| {
                    this.hover(move |style| style.bg(list_hover))
                })
                .on_click(cx.listener(move |this, _event, _window, cx| {
                    this.model.update(cx, |model, cx| {
                        model.settings_category = item;
                        cx.notify();
                    });
                }))
                .child(icon(category_icon(item)))
                .child(div().flex_1().min_w_0().truncate().child(item.label()));
            rail = rail.child(row);
        }

        rail = rail.child(
            div()
                .mt_auto()
                .pt_3()
                .border_t_1()
                .border_color(border)
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    Button::new("settings-edit-config")
                        .link()
                        .compact()
                        .label("Edit in mustel.jsonc")
                        .on_click(cx.listener(|this, _event, _window, cx| {
                            this.open_config_file(cx);
                        })),
                )
                .when_some(self.state.config_hint.clone(), |this, hint| {
                    this.child(div().text_xs().text_color(muted).child(hint))
                }),
        );

        let body = match category {
            SettingsCategory::Appearance => self.render_appearance(window, cx).into_any_element(),
            SettingsCategory::DatabaseList => self.render_database_list(cx).into_any_element(),
            SettingsCategory::Query => self.render_query_settings(cx).into_any_element(),
            SettingsCategory::AiProfiles => self.render_ai_profiles(cx).into_any_element(),
            SettingsCategory::Activity => self.activity_view.clone().into_any_element(),
            SettingsCategory::About => self.about_view.clone().into_any_element(),
        };

        let right_pane = if matches!(
            category,
            SettingsCategory::Activity | SettingsCategory::About
        ) {
            div()
                .flex_1()
                .min_h_0()
                .p_4()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().text_lg().child(category.label()))
                        .child(div().text_xs().text_color(muted).child(category.subtitle())),
                )
                .child(body)
                .into_any_element()
        } else {
            div()
                .id("gpui-settings-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p_5()
                .flex()
                .flex_col()
                .gap_4()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .pb_2()
                        .border_b_1()
                        .border_color(border)
                        .child(div().text_lg().child(category.label()))
                        .child(div().text_xs().text_color(muted).child(category.subtitle())),
                )
                .child(body)
                .into_any_element()
        };

        let _ = DEFAULT_READ_ONLY_QUERIES;

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .child(rail)
            .child(right_pane)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `Restore defaults` repõe tema e fontes, preservando `read_only`, paginação e perfis.
    #[test]
    fn restore_defaults_preserves_read_only_and_other_prefs() {
        let mut model = SettingsModel {
            chosen: Chosen {
                interface: Some("Inter".to_string()),
                editor: Some("JetBrains Mono".to_string()),
                scale: 1.25,
            },
            theme: GuiTheme::Dark,
            selection_list: SelectionListPrefs {
                paginate: true,
                page_size: 250,
            },
            read_only: false,
            ai_profiles: vec![AiProfile {
                id: "local".to_string(),
                name: "Local".to_string(),
                ..AiProfile::default()
            }],
            ai_active: "local".to_string(),
            ..SettingsModel::default()
        };

        model.restore_defaults();
        let prefs = model.to_prefs();
        assert_eq!(prefs.theme, GuiTheme::System);
        assert_eq!(prefs.interface_font, None);
        assert_eq!(prefs.editor_font, None);
        assert!(!prefs.read_only_queries, "read_only deve ser preservado");
        assert!(prefs.selection_list.paginate);
        assert_eq!(prefs.selection_list.page_size, 250);
        assert_eq!(prefs.ai.profiles.len(), 1);
    }

    /// `slug` dobra acentos e gera sufixo numérico em colisões.
    #[test]
    fn ai_profile_slug_folds_accents_and_avoids_collisions() {
        let first = slug("Rápido", &[]);
        assert_eq!(first, "rapido");
        let existing = vec![AiProfile {
            id: first,
            ..AiProfile::default()
        }];
        assert_eq!(slug("Rápido", &existing), "rapido-2");
    }

    /// Validação do perfil de IA exige nome, base URL válida e modelo.
    #[test]
    fn validate_ai_draft_checks_required_fields_and_url() {
        let missing_name = AiProfileDraft {
            base_url: "https://api.openai.com/v1".to_string(),
            model: "gpt-4.1".to_string(),
            ..AiProfileDraft::default()
        };
        assert!(validate_ai_draft(&missing_name, &[]).is_err());

        let invalid_url = AiProfileDraft {
            name: "Bad".to_string(),
            base_url: "ftp://example.com".to_string(),
            model: "m".to_string(),
            ..AiProfileDraft::default()
        };
        assert!(validate_ai_draft(&invalid_url, &[]).is_err());

        let valid = AiProfileDraft {
            name: "OpenAI".to_string(),
            base_url: "https://api.openai.com/v1".to_string(),
            model: "gpt-4.1-mini".to_string(),
            temperature: "0.2".to_string(),
            ..AiProfileDraft::default()
        };
        let profile = validate_ai_draft(&valid, &[]).expect("válido");
        assert_eq!(profile.id, "openai");
        assert_eq!(profile.name, "OpenAI");
    }

    /// O aviso do atalho de configuração aparece somente quando o arquivo ainda não existe.
    #[test]
    fn config_open_hint_checks_file_existence() {
        let dir = tempfile::tempdir().expect("tempdir");
        let missing = dir.path().join("mustel.jsonc");
        assert!(config_open_hint(&missing).is_some());
        std::fs::write(&missing, "{}").expect("grava");
        assert_eq!(config_open_hint(&missing), None);
    }
}
