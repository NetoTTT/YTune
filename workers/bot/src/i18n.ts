// Bot localization. English is the base; Discord sends the caller's client locale
// in interaction.locale, and command names/descriptions are localized with
// name_localizations/description_localizations (one command, no duplicate aliases).
// Languages follow the YTune app: pt-BR, en, de, es, fr, it, ja, zh-CN.

export type Lang = "en" | "pt" | "de" | "es" | "fr" | "it" | "ja" | "zh";

export function langOf(locale: unknown): Lang {
  const l = String(locale ?? "").toLowerCase();
  if (l.startsWith("pt")) return "pt";
  if (l.startsWith("de")) return "de";
  if (l.startsWith("es")) return "es";
  if (l.startsWith("fr")) return "fr";
  if (l.startsWith("it")) return "it";
  if (l.startsWith("ja")) return "ja";
  if (l.startsWith("zh")) return "zh";
  return "en";
}

// Discord locale keys for each non-English language.
const DISCORD_LOCALES: Record<Exclude<Lang, "en">, string[]> = {
  pt: ["pt-BR"],
  de: ["de"],
  es: ["es-ES", "es-419"],
  fr: ["fr"],
  it: ["it"],
  ja: ["ja"],
  zh: ["zh-CN"],
};

type Tr = Record<Lang, string>;

/** Builds a Discord *_localizations map from a translation row. */
export function loc(t: Tr): Record<string, string> {
  const out: Record<string, string> = {};
  for (const [lang, keys] of Object.entries(DISCORD_LOCALES)) for (const k of keys) out[k] = t[lang as Lang];
  return out;
}

// ------------------------------------------------------------ command names
// Names: lowercase, no spaces, <= 32 chars (Discord rule).

export const CMD = {
  link: { en: "link", pt: "vincular", de: "verknuepfen", es: "vincular", fr: "lier", it: "collega", ja: "連携", zh: "绑定" },
  unlink: { en: "unlink", pt: "desvincular", de: "trennen", es: "desvincular", fr: "delier", it: "scollega", ja: "連携解除", zh: "解绑" },
  recent: { en: "recent", pt: "recentes", de: "zuletzt", es: "recientes", fr: "recents", it: "recenti", ja: "最近", zh: "最近" },
  privacy: { en: "privacy", pt: "privacidade", de: "privatsphaere", es: "privacidad", fr: "confidentialite", it: "privacy", ja: "公開設定", zh: "隐私" },
  recovery: { en: "recovery", pt: "recuperacao", de: "wiederherstellung", es: "recuperacion", fr: "recuperation", it: "recupero", ja: "復旧コード", zh: "恢复码" },
  edit: { en: "edit", pt: "editar", de: "bearbeiten", es: "editar", fr: "modifier", it: "modifica", ja: "編集", zh: "编辑" },
  profile: { en: "profile", pt: "perfil", de: "profil", es: "perfil", fr: "profil", it: "profilo", ja: "プロフィール", zh: "资料" },
  delete: { en: "delete", pt: "apagar", de: "loeschen", es: "borrar", fr: "supprimer", it: "elimina", ja: "削除", zh: "删除" },
  // option names
  user: { en: "user", pt: "usuario", de: "nutzer", es: "usuario", fr: "utilisateur", it: "utente", ja: "ユーザー", zh: "用户" },
  confirm: { en: "confirm", pt: "confirmar", de: "bestaetigen", es: "confirmar", fr: "confirmer", it: "conferma", ja: "確認", zh: "确认" },
  hide: { en: "hide", pt: "ocultar", de: "verbergen", es: "ocultar", fr: "masquer", it: "nascondi", ja: "非表示", zh: "隐藏" },
  public: { en: "public", pt: "publico", de: "oeffentlich", es: "publico", fr: "public", it: "pubblico", ja: "公開", zh: "公开" },
} satisfies Record<string, Tr>;

export const DESC = {
  link: {
    en: "Get a code to connect YTune to your account",
    pt: "Gera um código para conectar o YTune à sua conta",
    de: "Erzeugt einen Code, um YTune mit deinem Konto zu verbinden",
    es: "Genera un código para conectar YTune a tu cuenta",
    fr: "Génère un code pour connecter YTune à ton compte",
    it: "Genera un codice per collegare YTune al tuo account",
    ja: "YTune をアカウントに連携するコードを発行します",
    zh: "生成将 YTune 绑定到你账号的代码",
  },
  unlink: {
    en: "Disconnect YTune from your account",
    pt: "Desconecta o YTune da sua conta",
    de: "Trennt YTune von deinem Konto",
    es: "Desconecta YTune de tu cuenta",
    fr: "Déconnecte YTune de ton compte",
    it: "Scollega YTune dal tuo account",
    ja: "YTune とアカウントの連携を解除します",
    zh: "解除 YTune 与你账号的绑定",
  },
  profile: {
    en: "Share a link to a YTune profile page",
    pt: "Compartilha o link de uma página de perfil do YTune",
    de: "Teilt einen Link zu einer YTune-Profilseite",
    es: "Comparte el enlace de una página de perfil de YTune",
    fr: "Partage le lien d'une page de profil YTune",
    it: "Condivide il link di una pagina profilo di YTune",
    ja: "YTune のプロフィールページのリンクを共有します",
    zh: "分享 YTune 个人资料页面的链接",
  },
  recent: {
    en: "Show the latest songs played on YTune",
    pt: "Mostra as últimas músicas ouvidas no YTune",
    de: "Zeigt die zuletzt in YTune gehörten Songs",
    es: "Muestra las últimas canciones escuchadas en YTune",
    fr: "Affiche les derniers titres écoutés sur YTune",
    it: "Mostra gli ultimi brani ascoltati su YTune",
    ja: "YTune で最近聴いた曲を表示します",
    zh: "显示在 YTune 上最近听过的歌曲",
  },
  user: {
    en: "Whose songs to show (their profile must be public)",
    pt: "De quem ver (precisa ter perfil público)",
    de: "Wessen Songs (Profil muss öffentlich sein)",
    es: "De quién ver (debe tener el perfil público)",
    fr: "De qui voir (son profil doit être public)",
    it: "Di chi vedere (deve avere il profilo pubblico)",
    ja: "表示するユーザー（プロフィール公開が必要）",
    zh: "查看谁的记录（对方需公开资料）",
  },
  hide: {
    en: "Show the reply only to you",
    pt: "Mostrar a resposta só para você",
    de: "Antwort nur dir anzeigen",
    es: "Mostrar la respuesta solo a ti",
    fr: "Afficher la réponse pour toi seul",
    it: "Mostra la risposta solo a te",
    ja: "返信を自分だけに表示します",
    zh: "仅自己可见",
  },
  privacy: {
    en: "Make your YTune profile public or private",
    pt: "Deixa seu perfil do YTune público ou privado",
    de: "Macht dein YTune-Profil öffentlich oder privat",
    es: "Hace tu perfil de YTune público o privado",
    fr: "Rend ton profil YTune public ou privé",
    it: "Rende il tuo profilo YTune pubblico o privato",
    ja: "YTune プロフィールを公開／非公開にします",
    zh: "将你的 YTune 资料设为公开或私密",
  },
  public: {
    en: "Should your profile be public?",
    pt: "Deixar o perfil público?",
    de: "Soll dein Profil öffentlich sein?",
    es: "¿Hacer público tu perfil?",
    fr: "Rendre ton profil public ?",
    it: "Rendere pubblico il profilo?",
    ja: "プロフィールを公開しますか？",
    zh: "是否公开你的资料？",
  },
  recovery: {
    en: "Generate a new recovery code",
    pt: "Gera um novo código de recuperação",
    de: "Erzeugt einen neuen Wiederherstellungscode",
    es: "Genera un nuevo código de recuperación",
    fr: "Génère un nouveau code de récupération",
    it: "Genera un nuovo codice di recupero",
    ja: "新しい復旧コードを発行します",
    zh: "生成新的恢复码",
  },
  edit: {
    en: "Get a private link to edit your YTune profile page",
    pt: "Gera um link privado para editar sua página de perfil do YTune",
    de: "Erzeugt einen privaten Link, um deine YTune-Profilseite zu bearbeiten",
    es: "Genera un enlace privado para editar tu página de perfil de YTune",
    fr: "Génère un lien privé pour modifier ta page de profil YTune",
    it: "Genera un link privato per modificare la tua pagina profilo YTune",
    ja: "YTune プロフィールページを編集する非公開リンクを発行します",
    zh: "生成用于编辑你的 YTune 资料页的私密链接",
  },
  delete: {
    en: "Delete all your data from the bot",
    pt: "Apaga todos os seus dados do bot",
    de: "Löscht alle deine Daten beim Bot",
    es: "Borra todos tus datos del bot",
    fr: "Supprime toutes tes données du bot",
    it: "Elimina tutti i tuoi dati dal bot",
    ja: "ボットに保存されたデータをすべて削除します",
    zh: "删除机器人保存的你的全部数据",
  },
  confirm: {
    en: "Confirm the action",
    pt: "Confirme a ação",
    de: "Aktion bestätigen",
    es: "Confirma la acción",
    fr: "Confirme l'action",
    it: "Conferma l'azione",
    ja: "操作を確認します",
    zh: "确认操作",
  },
} satisfies Record<string, Tr>;

export const CHOICE = {
  yes: { en: "Yes", pt: "Sim", de: "Ja", es: "Sí", fr: "Oui", it: "Sì", ja: "はい", zh: "是" },
  no: { en: "No", pt: "Não", de: "Nein", es: "No", fr: "Non", it: "No", ja: "いいえ", zh: "否" },
} satisfies Record<string, Tr>;

// ------------------------------------------------------------ replies
// {0}, {1} are placeholders filled by t().

const MSG = {
  notLinked: {
    en: "You haven't linked YTune yet. Use /{0} to get started.",
    pt: "Você ainda não vinculou o YTune. Use /{0} para começar.",
    de: "Du hast YTune noch nicht verknüpft. Nutze /{0}, um loszulegen.",
    es: "Aún no has vinculado YTune. Usa /{0} para empezar.",
    fr: "Tu n'as pas encore lié YTune. Utilise /{0} pour commencer.",
    it: "Non hai ancora collegato YTune. Usa /{0} per iniziare.",
    ja: "まだ YTune を連携していません。/{0} で始めましょう。",
    zh: "你还没有绑定 YTune。使用 /{0} 开始。",
  },
  otherNotLinked: {
    en: "That user hasn't linked YTune.",
    pt: "Esse usuário não vinculou o YTune.",
    de: "Diese Person hat YTune nicht verknüpft.",
    es: "Ese usuario no ha vinculado YTune.",
    fr: "Cet utilisateur n'a pas lié YTune.",
    it: "Questo utente non ha collegato YTune.",
    ja: "このユーザーは YTune を連携していません。",
    zh: "该用户尚未绑定 YTune。",
  },
  selfPrivate: {
    en: "Your profile is private. Make it public with /{0} to share it.",
    pt: "Seu perfil é privado. Deixe ele público com /{0} para compartilhar.",
    de: "Dein Profil ist privat. Mach es mit /{0} öffentlich, um es zu teilen.",
    es: "Tu perfil es privado. Hazlo público con /{0} para compartirlo.",
    fr: "Ton profil est privé. Rends-le public avec /{0} pour le partager.",
    it: "Il tuo profilo è privato. Rendilo pubblico con /{0} per condividerlo.",
    ja: "あなたのプロフィールは非公開です。共有するには /{0} で公開してください。",
    zh: "你的资料是私密的。使用 /{0} 设为公开后即可分享。",
  },
  private: {
    en: "That profile is private.",
    pt: "Esse perfil é privado.",
    de: "Dieses Profil ist privat.",
    es: "Ese perfil es privado.",
    fr: "Ce profil est privé.",
    it: "Questo profilo è privato.",
    ja: "このプロフィールは非公開です。",
    zh: "该资料是私密的。",
  },
  noneSelf: {
    en: "No songs recorded today or yesterday.",
    pt: "Nenhuma música registrada hoje ou ontem.",
    de: "Heute und gestern wurden keine Songs erfasst.",
    es: "No hay canciones registradas hoy ni ayer.",
    fr: "Aucun titre enregistré aujourd'hui ni hier.",
    it: "Nessun brano registrato oggi o ieri.",
    ja: "今日と昨日の再生記録はありません。",
    zh: "今天和昨天没有播放记录。",
  },
  noneOther: {
    en: "Nothing played today or yesterday.",
    pt: "Nada tocado hoje ou ontem.",
    de: "Heute und gestern wurde nichts gespielt.",
    es: "Nada reproducido hoy ni ayer.",
    fr: "Rien écouté aujourd'hui ni hier.",
    it: "Niente ascoltato oggi o ieri.",
    ja: "今日と昨日は何も再生されていません。",
    zh: "今天和昨天没有播放内容。",
  },
  recentTitle: {
    en: "Recently played", pt: "Ouvidas recentemente", de: "Zuletzt gehört", es: "Escuchado recientemente",
    fr: "Écouté récemment", it: "Ascoltati di recente", ja: "最近の再生", zh: "最近播放",
  },
  recentTitleBy: {
    en: "Recently played by {0}", pt: "Ouvidas recentemente por {0}", de: "Zuletzt gehört von {0}",
    es: "Escuchado recientemente por {0}", fr: "Écouté récemment par {0}", it: "Ascoltati di recente da {0}",
    ja: "{0} の最近の再生", zh: "{0} 最近播放",
  },
  listeningOn: {
    en: "{0} · listening on YTune", pt: "{0} · ouvindo no YTune", de: "{0} · hört auf YTune", es: "{0} · escuchando en YTune",
    fr: "{0} · écoute sur YTune", it: "{0} · ascolta su YTune", ja: "{0} · YTune で再生中", zh: "{0} · 正在 YTune 收听",
  },
  before: {
    en: "Before that", pt: "Antes disso", de: "Davor", es: "Antes de eso", fr: "Avant ça", it: "Prima di questo", ja: "その前", zh: "在此之前",
  },
  today: { en: "Today", pt: "Hoje", de: "Heute", es: "Hoy", fr: "Aujourd'hui", it: "Oggi", ja: "今日", zh: "今天" },
  plays: { en: "Plays", pt: "Músicas", de: "Wiedergaben", es: "Canciones", fr: "Écoutes", it: "Ascolti", ja: "再生数", zh: "播放" },
  topArtist: { en: "Top artist", pt: "Top artista", de: "Top-Artist", es: "Artista top", fr: "Artiste top", it: "Artista top", ja: "トップアーティスト", zh: "最常听艺人" },
  code: {
    en: "Your code: **{0}** (valid for 10 minutes)\nPaste it in YTune under Settings > Discord.",
    pt: "Seu código: **{0}** (vale por 10 minutos)\nCole este código no YTune em Configurações > Discord.",
    de: "Dein Code: **{0}** (10 Minuten gültig)\nFüge ihn in YTune unter Einstellungen > Discord ein.",
    es: "Tu código: **{0}** (válido por 10 minutos)\nPégalo en YTune en Ajustes > Discord.",
    fr: "Ton code : **{0}** (valable 10 minutes)\nColle-le dans YTune, Paramètres > Discord.",
    it: "Il tuo codice: **{0}** (valido 10 minuti)\nIncollalo in YTune in Impostazioni > Discord.",
    ja: "あなたのコード: **{0}**（10分間有効）\nYTune の 設定 > Discord に貼り付けてください。",
    zh: "你的代码：**{0}**（10 分钟内有效）\n请在 YTune 的 设置 > Discord 中粘贴。",
  },
  unlinkNo: {
    en: "Nothing changed. Use /{0} {1}:True to disconnect YTune.",
    pt: "Nada mudou. Use /{0} {1}:True para desconectar o YTune.",
    de: "Nichts geändert. Nutze /{0} {1}:True, um YTune zu trennen.",
    es: "Nada cambió. Usa /{0} {1}:True para desconectar YTune.",
    fr: "Rien n'a changé. Utilise /{0} {1}:True pour déconnecter YTune.",
    it: "Nulla è cambiato. Usa /{0} {1}:True per scollegare YTune.",
    ja: "変更はありません。連携を解除するには /{0} {1}:True を使ってください。",
    zh: "未做更改。使用 /{0} {1}:True 解除 YTune 绑定。",
  },
  unlinkOk: {
    en: "Done: YTune was disconnected. Your history is still saved; use /{0} to connect again or /{1} to remove everything.",
    pt: "Pronto: o YTune foi desconectado. Seu histórico continua salvo; use /{0} para conectar de novo ou /{1} para remover tudo.",
    de: "Fertig: YTune wurde getrennt. Dein Verlauf bleibt gespeichert; nutze /{0} zum erneuten Verbinden oder /{1}, um alles zu entfernen.",
    es: "Listo: YTune se desconectó. Tu historial sigue guardado; usa /{0} para conectar de nuevo o /{1} para borrarlo todo.",
    fr: "C'est fait : YTune est déconnecté. Ton historique reste enregistré ; utilise /{0} pour reconnecter ou /{1} pour tout supprimer.",
    it: "Fatto: YTune è stato scollegato. La cronologia resta salvata; usa /{0} per ricollegarlo o /{1} per eliminare tutto.",
    ja: "完了: YTune の連携を解除しました。履歴は保存されたままです。再連携は /{0}、すべて削除するには /{1}。",
    zh: "完成：已解除 YTune 绑定。你的记录仍会保留；使用 /{0} 重新绑定，或 /{1} 删除全部数据。",
  },
  pubOn: {
    en: "Your profile is now public.", pt: "Seu perfil agora é público.", de: "Dein Profil ist jetzt öffentlich.",
    es: "Tu perfil ahora es público.", fr: "Ton profil est maintenant public.", it: "Il tuo profilo ora è pubblico.",
    ja: "プロフィールを公開しました。", zh: "你的资料现已公开。",
  },
  pubOff: {
    en: "Your profile is now private.", pt: "Seu perfil agora é privado.", de: "Dein Profil ist jetzt privat.",
    es: "Tu perfil ahora es privado.", fr: "Ton profil est maintenant privé.", it: "Il tuo profilo ora è privato.",
    ja: "プロフィールを非公開にしました。", zh: "你的资料现已设为私密。",
  },
  recovery: {
    en: "New recovery code: **{0}**\nWe only keep a fingerprint of it, so the old one can't be shown: this one replaces it. Use it in YTune to move your history to another Discord account.",
    pt: "Novo código de recuperação: **{0}**\nGuardamos apenas um resumo dele, então não dá para mostrar o antigo: este substitui o anterior. Use-o no YTune para levar seu histórico para outra conta do Discord.",
    de: "Neuer Wiederherstellungscode: **{0}**\nWir speichern nur einen Fingerabdruck, daher kann der alte nicht angezeigt werden: dieser ersetzt ihn. Damit kannst du deinen Verlauf in YTune auf ein anderes Discord-Konto übertragen.",
    es: "Nuevo código de recuperación: **{0}**\nSolo guardamos una huella, así que no podemos mostrar el anterior: este lo reemplaza. Úsalo en YTune para llevar tu historial a otra cuenta de Discord.",
    fr: "Nouveau code de récupération : **{0}**\nNous n'en gardons qu'une empreinte, l'ancien ne peut donc pas être affiché : celui-ci le remplace. Utilise-le dans YTune pour transférer ton historique vers un autre compte Discord.",
    it: "Nuovo codice di recupero: **{0}**\nConserviamo solo un'impronta, quindi il vecchio non può essere mostrato: questo lo sostituisce. Usalo in YTune per spostare la cronologia su un altro account Discord.",
    ja: "新しい復旧コード: **{0}**\n保存しているのは指紋のみのため、以前のコードは表示できません（このコードが置き換えます）。YTune で別の Discord アカウントに履歴を移すときに使います。",
    zh: "新的恢复码：**{0}**\n我们只保存其指纹，因此无法显示旧码：此码将替换旧码。在 YTune 中使用它可将记录转移到另一个 Discord 账号。",
  },
  deleteNo: {
    en: "Nothing was deleted. Use /{0} {1}:True to remove all your data.",
    pt: "Nada foi apagado. Use /{0} {1}:True para remover todos os seus dados.",
    de: "Nichts wurde gelöscht. Nutze /{0} {1}:True, um alle deine Daten zu entfernen.",
    es: "No se borró nada. Usa /{0} {1}:True para eliminar todos tus datos.",
    fr: "Rien n'a été supprimé. Utilise /{0} {1}:True pour effacer toutes tes données.",
    it: "Nulla è stato eliminato. Usa /{0} {1}:True per rimuovere tutti i tuoi dati.",
    ja: "何も削除されていません。すべて削除するには /{0} {1}:True を使ってください。",
    zh: "未删除任何内容。使用 /{0} {1}:True 删除你的全部数据。",
  },
  deleted: {
    en: "All your data was deleted.", pt: "Todos os seus dados foram apagados.", de: "Alle deine Daten wurden gelöscht.",
    es: "Todos tus datos fueron borrados.", fr: "Toutes tes données ont été supprimées.", it: "Tutti i tuoi dati sono stati eliminati.",
    ja: "すべてのデータを削除しました。", zh: "你的全部数据已删除。",
  },
  nothingStored: {
    en: "There was no data of yours stored.", pt: "Não havia dados seus guardados.", de: "Es waren keine Daten von dir gespeichert.",
    es: "No había datos tuyos guardados.", fr: "Aucune donnée te concernant n'était enregistrée.", it: "Non c'erano tuoi dati salvati.",
    ja: "保存されたデータはありませんでした。", zh: "没有保存你的任何数据。",
  },
  editLink: {
    en: "Your profile edit link (valid for 10 minutes, works only once):\n{0}\nDon't share it: anyone with this link can change your profile.",
    pt: "Seu link para editar o perfil (vale por 10 minutos e só funciona uma vez):\n{0}\nNão compartilhe: quem tiver este link pode alterar seu perfil.",
    de: "Dein Link zum Bearbeiten des Profils (10 Minuten gültig, nur einmal nutzbar):\n{0}\nNicht teilen: Wer diesen Link hat, kann dein Profil ändern.",
    es: "Tu enlace para editar el perfil (válido por 10 minutos, solo funciona una vez):\n{0}\nNo lo compartas: cualquiera con este enlace puede cambiar tu perfil.",
    fr: "Ton lien pour modifier le profil (valable 10 minutes, utilisable une seule fois) :\n{0}\nNe le partage pas : toute personne ayant ce lien peut modifier ton profil.",
    it: "Il tuo link per modificare il profilo (valido 10 minuti, funziona una sola volta):\n{0}\nNon condividerlo: chiunque abbia questo link può modificare il tuo profilo.",
    ja: "プロフィール編集リンク（10分間有効、1回のみ使用可）:\n{0}\n共有しないでください。このリンクを持つ人は誰でもプロフィールを変更できます。",
    zh: "你的资料编辑链接（10 分钟内有效，仅可使用一次）：\n{0}\n请勿分享：任何拿到此链接的人都能修改你的资料。",
  },
  unknownUser: {
    en: "Unknown user.", pt: "Usuário desconhecido.", de: "Unbekannter Nutzer.", es: "Usuario desconocido.",
    fr: "Utilisateur inconnu.", it: "Utente sconosciuto.", ja: "不明なユーザーです。", zh: "未知用户。",
  },
  unknownCmd: {
    en: "Unknown command.", pt: "Comando desconhecido.", de: "Unbekannter Befehl.", es: "Comando desconocido.",
    fr: "Commande inconnue.", it: "Comando sconosciuto.", ja: "不明なコマンドです。", zh: "未知命令。",
  },
} satisfies Record<string, Tr>;

export type MsgKey = keyof typeof MSG;

export function t(lang: Lang, key: MsgKey, ...args: string[]): string {
  return MSG[key][lang].replace(/\{(\d)\}/g, (_, i) => args[Number(i)] ?? "");
}

/** Localized command/option name for use inside reply text. */
export function cmd(lang: Lang, key: keyof typeof CMD): string {
  return CMD[key][lang];
}
