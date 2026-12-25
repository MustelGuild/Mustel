//! Toasts: recados efêmeros de ação, no rodapé da janela.
//!
//! A mecânica vem do `egui-notify` e do `egui-toast` (ambos MIT), mas sem dependência nova: o toast
//! é desenhado com os widgets, a fonte de ícones e as cores de estado do próprio projeto.
//!
//! O ciclo é o mesmo das duas: **entra** (fade + deslize de baixo), fica **ocioso** contando o tempo
//! e **sai** — por tempo ou pelo `X`. O tempo **pausa no hover**, para dar tempo de ler, e a barra
//! fina embaixo mostra quanto falta (4 s; **6 s** no erro). A barra pede os próprios quadros, então
//! anda mesmo com o mouse parado.
//!
//! Escolhas que diferem das bibliotecas, para caber aqui:
//! - ícone e cor saem de [`crate::icons`]/[`crate::theme`] (Heroicons e o par claro/escuro), não de
//!   emoji;
//! - a mensagem **repete** reinicia o relógio em vez de empilhar outra igual (o mesmo "salvo" duas
//!   vezes não vira dois balões);
//! - só o `X` fecha: o corpo não é botão, então dá para mirar o texto sem medo de dispensar o
//!   recado — e o erro ganha um `Copy` (o texto em si não é selecionável);
//! - o estado mora em [`Toasts`], no `App`, e não na memória do `egui` — é testável sem janela.

use std::time::Duration;

use crate::icons::{self, Icon};
use crate::state::toast_state::Toast;
pub(crate) use crate::state::toast_state::{Kind, ToastEvent, Toasts};
use crate::theme;

/// Largura reservada para cada botão de ação (`Copy`, `X`): o texto quebra linha sabendo que eles
/// existem.
const ACTION_WIDTH: f32 = 26.0;

/// Intervalo entre quadros enquanto há balão na tela: é o que faz a barra de tempo andar sem
/// depender do mouse (a janela dorme quando ninguém pede repintura).
const REFRESH: f32 = 1.0 / 30.0;
/// Duração do fade/deslize de entrada e de saída.
const FADE: f32 = 0.18;
/// Distância da borda inferior da janela.
const MARGIN: f32 = 16.0;
/// Espaço entre toasts empilhados.
const SPACING: f32 = 8.0;
/// Largura máxima: mensagem longa quebra linha em vez de esticar o balão.
const MAX_WIDTH: f32 = 460.0;
/// Deslocamento vertical durante a entrada/saída (px).
const SLIDE: f32 = 10.0;

/// Ícone da fonte embutida para o tom do recado.
fn kind_icon(kind: Kind) -> Icon {
    match kind {
        Kind::Info => Icon::Info,
        Kind::Success => Icon::Check,
        Kind::Warning => Icon::Warning,
        Kind::Error => Icon::Cross,
    }
}

/// Cor do ícone e da barra de tempo, no tema ativo.
fn kind_color(kind: Kind, ui: &egui::Ui) -> egui::Color32 {
    match kind {
        Kind::Info => ui.visuals().text_color(),
        Kind::Success => theme::success(ui),
        Kind::Warning => theme::warning(ui),
        Kind::Error => theme::danger(ui),
    }
}

/// O que a pintura devolveu para o `show`.
struct Painted {
    response: egui::Response,
    action: bool,
    close: bool,
}

/// Desenha o balão — moldura, ícone, mensagem que quebra linha, ações e barra — e devolve a
/// resposta da **moldura** (hover), mais o que foi clicado.
fn paint_toast(toast: &mut Toast, ui: &mut egui::Ui) -> Painted {
    let mut action_clicked = false;
    let mut close_clicked = false;
    let frame = egui::Frame::window(ui.style())
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let size = ui.text_style_height(&egui::TextStyle::Body);
                ui.label(
                    egui::RichText::new(kind_icon(toast.kind()).glyph().to_string())
                        .font(icons::font_id(size))
                        .color(kind_color(toast.kind(), ui)),
                );
                // `wrap()` explícito: em layout horizontal o padrão do `Label` é **estender**,
                // e a mensagem longa esticaria o balão sem limite. O espaço das ações entra na
                // conta **antes** de medir o texto; senão os botões empurram a moldura além de
                // `MAX_WIDTH`.
                let buttons = if toast.kind() == Kind::Error {
                    2.0
                } else {
                    1.0
                };
                let mut reserved = buttons * (ACTION_WIDTH + ui.spacing().item_spacing.x);
                if let Some(label) = toast.action() {
                    reserved += crate::test_button::width(ui, label) + ui.spacing().item_spacing.x;
                }
                let wrap = (ui.available_width() - reserved).max(1.0);
                ui.scope(|ui| {
                    ui.set_max_width(wrap);
                    // `selectable(false)`: o texto não vira seleção com o mouse (a cópia é o
                    // botão ao lado do `X`); arrastar sobre o balão não abre seleção azul.
                    ui.add(egui::Label::new(toast.message()).wrap().selectable(false));
                });
                if toast.kind() == Kind::Error
                    && icons::button_sized(ui, Icon::Copy, ACTION_WIDTH)
                        .on_hover_text("Copy")
                        .clicked()
                {
                    ui.ctx().copy_text(toast.message().to_string());
                }
                if let Some(label) = toast.action()
                    && ui.button(label).clicked()
                {
                    action_clicked = true;
                }
                // Só o `X` fecha: o corpo não é botão (um clique perdido não dispensa o recado).
                if icons::button_sized(ui, Icon::Close, ACTION_WIDTH)
                    .on_hover_text("Dismiss")
                    .clicked()
                {
                    close_clicked = true;
                    toast.mark_closing();
                }
            });
        });

    // Barra: no toast comum é o tempo restante; no sticky com download, o progresso.
    let fraction = toast.progress_fraction();
    if toast.shows_bar() && !toast.is_closing() && fraction > 0.0 {
        let rect = frame.response.rect;
        let mut clip = rect;
        clip.set_top(rect.bottom() - 2.0);
        clip.set_right(rect.left() + rect.width() * fraction);
        let color = kind_color(toast.kind(), ui).gamma_multiply(0.65);
        ui.painter()
            .with_clip_rect(clip)
            .rect_filled(rect, 0, color);
    }

    Painted {
        response: frame.response,
        action: action_clicked,
        close: close_clicked,
    }
}

impl Toasts {
    /// Desenha e avança os toasts. Chamado **uma vez por quadro**, depois de tudo.
    ///
    /// Devolve o que o usuário clicou (ação ou `X`) para o app agir.
    pub(crate) fn show(&mut self, ctx: &egui::Context) -> Vec<ToastEvent> {
        let mut events = Vec::new();
        if self.is_empty() {
            return events;
        }

        let now = ctx.input(|input| input.time);
        let mut items = self.take_items();
        let mut keep = Vec::with_capacity(items.len());
        // Distância do rodapé até o **fundo** do próximo balão.
        let mut bottom = -MARGIN;

        for mut toast in items.drain(..) {
            let id = egui::Id::unique(("mustel-toast", toast.id().raw()));
            let eased = ctx.animate_bool_with_time(id.with("anim"), !toast.is_closing(), FADE);
            let offset = egui::vec2(0.0, bottom + (1.0 - eased) * SLIDE);

            let area = egui::Area::new(id)
                .anchor(egui::Align2::CENTER_BOTTOM, offset)
                .order(egui::Order::Foreground)
                .interactable(true)
                .show(ctx, |ui| {
                    ui.set_opacity(eased);
                    ui.set_max_width(MAX_WIDTH);
                    paint_toast(&mut toast, ui)
                });

            let painted = area.inner;
            let response = painted.response;
            if painted.action {
                events.push(ToastEvent::Action(toast.id()));
            }
            if painted.close {
                events.push(ToastEvent::Closed(toast.id()));
            }

            let hovered = response.contains_pointer();
            // Relógio de **parede**, com teto por quadro: entre duas repinturas a janela pode
            // dormir muito mais que um quadro, e o quadro do despertar não pode comer o prazo
            // inteiro (o balão sumiria no clique que trouxe a janela de volta).
            toast.tick_with_time(now, hovered);

            if !toast.is_closing() && !toast.is_sticky() && !hovered {
                // Um quadro a cada `REFRESH`: sem isso a janela dorme e a barra de tempo fica
                // parada até o próximo evento. No hover não há o que animar: a pausa é
                // intencional, e o movimento do ponteiro acorda a janela quando ele sai.
                let step = toast.remaining().clamp(0.0, REFRESH);
                ctx.request_repaint_after(Duration::from_secs_f32(step));
            }
            // A saída também precisa de quadros: `closing` acabou de virar **depois** de a
            // animação ser avaliada, e o `animate_bool_with_time` só pede repintura quando ela
            // já está em curso — sem esta linha, o fade ficaria parado em opacidade 1.
            if toast.is_closing() || eased < 1.0 {
                ctx.request_repaint();
            }

            if toast.is_closing() && eased <= 0.0 {
                continue;
            }

            bottom -= response.rect.height() + SPACING;
            keep.push(toast);
        }

        self.set_items(keep);
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toast() -> Toast {
        Toast::new(1, Kind::Success, "Salvo")
    }

    /// O toast visível pede quadros sozinho: é o que faz a barra de tempo andar sem o mouse.
    /// CONTRACT: IF-263
    #[test]
    fn a_visible_toast_asks_for_frames_so_the_bar_moves() {
        let ctx = egui::Context::default();
        let mut toasts = Toasts::default();
        toasts.success("Perfil salvo");

        let _ = frame(&ctx, &mut toasts, 0.0);
        // 0,5 s: o fade de entrada (0,18 s) já terminou, então não é ele quem pede repintura.
        let output = frame(&ctx, &mut toasts, 0.5);

        let delay = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        assert!(
            delay <= Duration::from_millis(50),
            "a barra pediu repintura com atraso de {delay:?}"
        );
    }

    /// Desenha um quadro com os eventos dados (ponteiro, teclado).
    fn frame_with(
        ctx: &egui::Context,
        toasts: &mut Toasts,
        time: f64,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 700.0),
            )),
            time: Some(time),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            let _ = toasts.show(ui.ctx());
        });
        output.textures_delta.clear();
        output
    }

    /// Como [`frame_with`], mas devolvendo também os eventos dos toasts.
    fn frame_events(
        ctx: &egui::Context,
        toasts: &mut Toasts,
        time: f64,
        events: Vec<egui::Event>,
    ) -> (egui::FullOutput, Vec<ToastEvent>) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 700.0),
            )),
            time: Some(time),
            events,
            ..Default::default()
        };
        let mut toast_events = Vec::new();
        let mut output = ctx.run_ui(input, |ui| {
            toast_events.extend(toasts.show(ui.ctx()));
        });
        output.textures_delta.clear();
        (output, toast_events)
    }

    /// Desenha um quadro no instante `time` e devolve as formas pintadas (sem as texturas, que
    /// fazer soltar um `FullOutput` com deltas pendentes é panic do `epaint`).
    fn frame(ctx: &egui::Context, toasts: &mut Toasts, time: f64) -> egui::FullOutput {
        frame_with(ctx, toasts, time, Vec::new())
    }

    /// Um clique completo (aperta e solta) na posição `pos`.
    fn click(
        ctx: &egui::Context,
        toasts: &mut Toasts,
        time: f64,
        pos: egui::Pos2,
    ) -> egui::FullOutput {
        let _ = frame_with(
            ctx,
            toasts,
            time,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: Default::default(),
                },
            ],
        );
        frame_with(
            ctx,
            toasts,
            time + 0.05,
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Default::default(),
            }],
        )
    }

    /// Onde o texto `wanted` foi pintado (posição e tamanho), para mirar um clique nele.
    fn text_at(
        shapes: &[egui::epaint::ClippedShape],
        wanted: &str,
    ) -> Option<(egui::Pos2, egui::Vec2)> {
        fn walk(shape: &egui::Shape, wanted: &str, out: &mut Option<(egui::Pos2, egui::Vec2)>) {
            match shape {
                egui::Shape::Text(text) if text.galley.text() == wanted => {
                    *out = Some((text.pos, text.galley.size()));
                }
                egui::Shape::Vec(shapes) => {
                    for shape in shapes {
                        walk(shape, wanted, out);
                    }
                }
                _ => {}
            }
        }

        let mut found = None;
        for clipped in shapes {
            walk(&clipped.shape, wanted, &mut found);
        }
        found
    }

    /// Um clique fora do balão **não** o dispensa: ele só fecha no `X`.
    /// CONTRACT: IF-263
    #[test]
    fn clicking_outside_the_toast_does_not_close_it() {
        let ctx = egui::Context::default();
        let mut toasts = Toasts::default();
        toasts.success("Perfil salvo");

        let _ = frame(&ctx, &mut toasts, 0.0);
        let _ = frame(&ctx, &mut toasts, 0.5);
        let _ = click(&ctx, &mut toasts, 0.6, egui::pos2(20.0, 20.0));

        assert!(
            toasts.items().iter().all(|toast| !toast.is_closing()),
            "clique longe do balão não fecha"
        );
    }

    /// Nem no corpo do balão: o corpo não é botão.
    /// CONTRACT: IF-263
    #[test]
    fn clicking_the_body_does_not_close_it() {
        let ctx = egui::Context::default();
        let mut toasts = Toasts::default();
        toasts.success("Perfil salvo");

        let _ = frame(&ctx, &mut toasts, 0.0);
        let output = frame(&ctx, &mut toasts, 0.5);
        let (pos, size) = text_at(&output.shapes, "Perfil salvo").expect("a mensagem foi pintada");
        let _ = click(&ctx, &mut toasts, 0.6, pos + size / 2.0);

        assert!(
            toasts.items().iter().all(|toast| !toast.is_closing()),
            "clique no corpo não fecha"
        );
    }

    /// O `X` fecha — é a única forma de dispensar pelo mouse.
    /// CONTRACT: IF-263
    #[test]
    fn clicking_the_close_button_closes_it() {
        let ctx = egui::Context::default();
        let mut toasts = Toasts::default();
        toasts.success("Perfil salvo");

        let _ = frame(&ctx, &mut toasts, 0.0);
        let output = frame(&ctx, &mut toasts, 0.5);
        let close = Icon::Close.glyph().to_string();
        let (pos, size) = text_at(&output.shapes, &close).expect("o X foi pintado");
        let _ = click(&ctx, &mut toasts, 0.6, pos + size / 2.0);

        assert!(
            toasts.items().iter().any(|toast| toast.is_closing()),
            "o X fecha"
        );
    }

    /// Um toast sticky **não** expira: só o X (ou o app) o remove.
    /// CONTRACT: IF-269
    /// CONTRACT: IF-269
    #[test]
    fn a_sticky_toast_does_not_expire() {
        let ctx = egui::Context::default();
        let mut toasts = Toasts::default();
        let id = toasts.sticky(Kind::Info, "Mustel 1.1.0 is available.", Some("Update"));

        let _ = frame(&ctx, &mut toasts, 0.0);
        let _ = frame(&ctx, &mut toasts, 10.0);

        assert!(
            toasts
                .items()
                .iter()
                .all(|toast| toast.id() == id && !toast.is_closing()),
            "o sticky continua na tela"
        );
    }

    /// O botão de ação emite `Action` com o id do toast e **não** fecha o balão.
    /// CONTRACT: IF-269
    /// CONTRACT: IF-269
    #[test]
    fn the_action_button_emits_an_event() {
        let ctx = egui::Context::default();
        let mut toasts = Toasts::default();
        let id = toasts.sticky(Kind::Info, "Mustel 1.1.0 is available.", Some("Update"));

        let _ = frame(&ctx, &mut toasts, 0.0);
        let output = frame(&ctx, &mut toasts, 0.5);
        let (pos, size) = text_at(&output.shapes, "Update").expect("o botão foi pintado");
        let target = pos + size / 2.0;

        let _ = frame_events(
            &ctx,
            &mut toasts,
            0.55,
            vec![
                egui::Event::PointerMoved(target),
                egui::Event::PointerButton {
                    pos: target,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        let (_, events) = frame_events(
            &ctx,
            &mut toasts,
            0.6,
            vec![egui::Event::PointerButton {
                pos: target,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );

        assert!(events.contains(&ToastEvent::Action(id)), "{events:?}");
        assert!(
            toasts.items().iter().all(|toast| !toast.is_closing()),
            "a ação não fecha o balão"
        );
    }

    /// O X emite `Closed` — é o evento que o app usa para dispensar ou cancelar o download.
    /// CONTRACT: IF-269
    /// CONTRACT: IF-269
    #[test]
    fn the_close_button_emits_a_closed_event() {
        let ctx = egui::Context::default();
        let mut toasts = Toasts::default();
        let id = toasts.sticky(Kind::Info, "Mustel 1.1.0 is available.", Some("Update"));

        let _ = frame(&ctx, &mut toasts, 0.0);
        let output = frame(&ctx, &mut toasts, 0.5);
        let close = Icon::Close.glyph().to_string();
        let (pos, size) = text_at(&output.shapes, &close).expect("o X foi pintado");
        let target = pos + size / 2.0;

        let _ = frame_events(
            &ctx,
            &mut toasts,
            0.55,
            vec![
                egui::Event::PointerMoved(target),
                egui::Event::PointerButton {
                    pos: target,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        let (_, events) = frame_events(
            &ctx,
            &mut toasts,
            0.6,
            vec![egui::Event::PointerButton {
                pos: target,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );

        assert!(events.contains(&ToastEvent::Closed(id)), "{events:?}");
        assert!(toasts.items().iter().any(|toast| toast.is_closing()));
    }

    /// O erro ganha um `Copy` ao lado do `X`: põe a mensagem na área de transferência e **não**
    /// fecha o balão.
    /// CONTRACT: IF-263
    #[test]
    fn the_copy_button_copies_the_error_and_keeps_the_toast() {
        let ctx = egui::Context::default();
        let mut toasts = Toasts::default();
        let message = "Local: Connection failed";
        toasts.notify(Kind::Error, message);

        let _ = frame(&ctx, &mut toasts, 0.0);
        let output = frame(&ctx, &mut toasts, 0.5);
        let copy = Icon::Copy.glyph().to_string();
        let (pos, size) = text_at(&output.shapes, &copy).expect("o Copy foi pintado");
        let output = click(&ctx, &mut toasts, 0.6, pos + size / 2.0);

        assert!(
            output.platform_output.commands.iter().any(|command| {
                matches!(command, egui::OutputCommand::CopyText(text) if text == message)
            }),
            "copiou o erro: {:?}",
            output.platform_output.commands
        );
        assert!(
            toasts.items().iter().all(|toast| !toast.is_closing()),
            "copiar não fecha"
        );
    }

    /// Só o erro oferece o `Copy`: sucesso e aviso não têm o que copiar.
    /// CONTRACT: IF-263
    #[test]
    fn only_errors_offer_the_copy_button() {
        let ctx = egui::Context::default();
        let mut toasts = Toasts::default();
        toasts.success("Perfil salvo");

        let _ = frame(&ctx, &mut toasts, 0.0);
        let output = frame(&ctx, &mut toasts, 0.5);
        let copy = Icon::Copy.glyph().to_string();

        assert!(
            text_at(&output.shapes, &copy).is_none(),
            "sem Copy num toast de sucesso"
        );
    }

    /// O texto do balão **não** pode ser selecionado com o mouse: arrastar sobre a mensagem não
    /// deixa seleção (nem manda o texto para a seleção primária). A cópia é o botão.
    /// CONTRACT: IF-263
    #[test]
    fn the_message_cannot_be_selected_with_the_mouse() {
        let ctx = egui::Context::default();
        let mut toasts = Toasts::default();
        let message = "Local: Connection failed";
        toasts.notify(Kind::Error, message);

        let _ = frame(&ctx, &mut toasts, 0.0);
        let output = frame(&ctx, &mut toasts, 0.5);
        let (pos, size) = text_at(&output.shapes, message).expect("a mensagem foi pintada");
        let start = pos + egui::vec2(2.0, size.y / 2.0);
        let end = pos + egui::vec2(size.x - 2.0, size.y / 2.0);

        let _ = frame_with(
            &ctx,
            &mut toasts,
            0.6,
            vec![
                egui::Event::PointerMoved(start),
                egui::Event::PointerButton {
                    pos: start,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: Default::default(),
                },
            ],
        );
        let _ = frame_with(
            &ctx,
            &mut toasts,
            0.65,
            vec![egui::Event::PointerMoved(end)],
        );
        let output = frame_with(
            &ctx,
            &mut toasts,
            0.7,
            vec![egui::Event::PointerButton {
                pos: end,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Default::default(),
            }],
        );

        assert!(
            !output.platform_output.commands.iter().any(|command| {
                matches!(
                    command,
                    egui::OutputCommand::TextSelectionSettled(_) | egui::OutputCommand::CopyText(_)
                )
            }),
            "nada foi selecionado: {:?}",
            output.platform_output.commands
        );
    }

    /// O quadro em que o prazo vence pede repintura **imediata** — sem isso o fade de saída não
    /// andaria (o `animate_bool_with_time` só agenda quadros quando a animação já começou, e a
    /// saída só começa neste quadro).
    /// CONTRACT: IF-263
    #[test]
    fn the_frame_that_starts_the_exit_asks_for_another_one() {
        let ctx = egui::Context::default();
        let mut toasts = Toasts::default();
        toasts.success("Perfil salvo");

        let _ = frame(&ctx, &mut toasts, 0.0);
        // O fade de entrada já terminou quando o prazo vence: assim quem pede repintura no quadro
        // final é **só** a saída, e não a animação de entrada.
        let _ = frame(&ctx, &mut toasts, 0.3);
        toasts.items_mut()[0].set_remaining(0.05);
        let output = frame(&ctx, &mut toasts, 0.4);

        assert!(
            toasts.items().iter().any(|toast| toast.is_closing()),
            "o prazo venceu"
        );
        let delay = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        assert!(
            delay.is_zero(),
            "a saída pediu repintura com atraso de {delay:?}"
        );
    }

    /// O toast aparece na tela com a mensagem, depois do fade de entrada.
    ///
    /// No primeiro quadro a opacidade é **zero** (o `Painter` descarta o texto), então o teste
    /// avança o relógio para além de `FADE`, como a janela faria em dois quadros.
    /// CONTRACT: IF-263
    #[test]
    fn a_toast_paints_its_message() {
        let ctx = egui::Context::default();
        let mut toasts = Toasts::default();
        toasts.success("Perfil salvo");

        let _ = frame(&ctx, &mut toasts, 0.0);
        let output = frame(&ctx, &mut toasts, 0.5);

        let mut texts = Vec::new();
        collect_text(&output.shapes, &mut texts);
        assert!(
            texts.iter().any(|text| text == "Perfil salvo"),
            "a mensagem foi pintada: {texts:?}"
        );
    }

    /// A janela pode dormir entre repinturas (sem foco, por exemplo): o quadro que a acorda não
    /// pode consumir o prazo inteiro — senão o balão fecharia no clique que trouxe a janela de
    /// volta, e não no `X`.
    /// CONTRACT: IF-263
    #[test]
    fn a_long_idle_gap_does_not_empty_the_countdown() {
        let ctx = egui::Context::default();
        let mut toasts = Toasts::default();
        toasts.success("Perfil salvo");

        let _ = frame(&ctx, &mut toasts, 0.0);
        let _ = frame(&ctx, &mut toasts, 10.0);

        assert!(
            toasts.items().iter().all(|toast| !toast.is_closing()),
            "a pausa da janela não vence o prazo"
        );
    }

    /// Mensagem longa **quebra linha** em vez de esticar o balão além de `MAX_WIDTH`.
    /// CONTRACT: IF-263
    #[test]
    fn a_long_message_wraps_instead_of_stretching() {
        let ctx = egui::Context::default();
        let mut toasts = Toasts::default();
        toasts.notify(
            Kind::Error,
            "Could not save the AI session because the directory is read-only \
             and the file could not be replaced",
        );

        let _ = frame(&ctx, &mut toasts, 0.0);
        let output = frame(&ctx, &mut toasts, 0.5);

        let mut rows = Vec::new();
        collect_text_rows(&output.shapes, &mut rows);
        assert!(
            rows.iter().any(|rows| *rows > 1),
            "a mensagem longa quebrou em mais de uma linha: {rows:?}"
        );
    }

    /// O balão não passa de `MAX_WIDTH`, mesmo com mensagem longa.
    /// CONTRACT: IF-263
    #[test]
    fn a_toast_never_grows_beyond_the_max_width() {
        let ctx = egui::Context::default();
        let mut toast = Toast::new(
            toast().id().raw(),
            Kind::Success,
            "A message long enough to need wrapping and then a few more words \
             to be sure it does not fit on a single line",
        );
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 700.0),
            )),
            ..Default::default()
        };

        let mut width = 0.0_f32;
        let mut output = ctx.run_ui(input, |ui| {
            let area =
                egui::Area::new(egui::Id::unique("mustel-toast-width-test")).show(ui.ctx(), |ui| {
                    ui.set_max_width(MAX_WIDTH);
                    paint_toast(&mut toast, ui).response
                });
            width = area.inner.rect.width();
        });
        output.textures_delta.clear();

        assert!(
            width <= MAX_WIDTH + 1.0,
            "o balão esticou para {width}px (teto de {MAX_WIDTH}px)"
        );
    }

    /// Junta o texto de todo `Shape::Text`, descendo nos grupos.
    fn collect_text(shapes: &[egui::epaint::ClippedShape], out: &mut Vec<String>) {
        fn walk(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(text) => out.push(text.galley.text().to_string()),
                egui::Shape::Vec(shapes) => {
                    for shape in shapes {
                        walk(shape, out);
                    }
                }
                _ => {}
            }
        }

        for clipped in shapes {
            walk(&clipped.shape, out);
        }
    }

    /// Quantas linhas cada texto pintado ocupa.
    fn collect_text_rows(shapes: &[egui::epaint::ClippedShape], out: &mut Vec<usize>) {
        fn walk(shape: &egui::Shape, out: &mut Vec<usize>) {
            match shape {
                egui::Shape::Text(text) => out.push(text.galley.rows.len()),
                egui::Shape::Vec(shapes) => {
                    for shape in shapes {
                        walk(shape, out);
                    }
                }
                _ => {}
            }
        }

        for clipped in shapes {
            walk(&clipped.shape, out);
        }
    }
}
