// Português (Brasil): the same keys as strings.ts, which has the notes about where each text appears.
import { MAX_MEMORY_CHARS } from '../core/memories.js';
import type { Strings } from './strings.js';

const MEMORY_LIMIT = MAX_MEMORY_CHARS.toLocaleString('pt-BR');
const ago = new Intl.RelativeTimeFormat('pt-BR', { numeric: 'auto' });
const signInBody = 'Seu Claude principal fecha enquanto você entra na conta (se a janela dele estava aberta, ela volta depois). '
  + 'Não feche o launcher até terminar.';

export const portuguese: Strings = {
  appName: 'Multi-Account Launcher for AI',
  greetings: {
    lateNight: [
      'Boa noite, {name}',
      'Ainda de pé, {name}?',
      'Modo coruja, {name}',
      'Madrugada adentro, {name}',
      'A casa dorme, {name}',
      'Já passou da meia-noite, {name}',
      'Turno da lua, {name}?',
    ],
    earlyMorning: [
      'Bom dia, {name}',
      'Começando cedo, {name}',
      'De pé com o sol, {name}',
      'Primeira luz do dia, {name}',
      'Primeiro o café, {name}?',
    ],
    morning: [
      'Bom dia, {name}',
      'Café na mão, {name}?',
      'Quando quiser, {name}',
      'Para onde vamos hoje, {name}?',
      'Qual é o plano, {name}?',
    ],
    midday: [
      'Boa tarde, {name}',
      'Já almoçou, {name}?',
      'Metade do dia, {name}',
      'Pausa para o almoço, {name}?',
    ],
    afternoon: [
      'Boa tarde, {name}',
      'De volta ao trabalho, {name}',
      'Por onde começamos, {name}?',
      'Como vai o dia, {name}?',
      'Hora do café, {name}?',
      'Mais um gás, {name}?',
    ],
    evening: [
      'Boa noite, {name}',
      'Chegou a noite, {name}',
      'Como foi o dia, {name}?',
      'Reta final, {name}',
    ],
    night: [
      'Boa noite, {name}',
      'Encerrando o dia, {name}?',
      'Só mais uma coisa, {name}?',
      'A última do dia, {name}?',
      'Turno da noite, {name}?',
    ],
  },
  anyTimeGreetings: [
    'Que bom te ver, {name}',
    'Qual vai ser hoje, {name}?',
    'Oi, {name}',
  ],
  dayGreetings: {
    0: ['Domingo sem pressa, {name}?', 'Modo fim de semana, {name}'],
    1: ['Semana nova, {name}'],
    5: ['Sextou, {name}'],
    6: ['Modo fim de semana, {name}'],
  },
  rareGreetings: [
    'Olha quem voltou: {name}',
    'Que surpresa boa, {name}',
    'Que reviravolta, {name}',
    'Os cartões sentiram sua falta, {name}',
  ],
  greetingNoName: '', // "Boa tarde, você" is not something people say: just "Boa tarde"
  editName: 'Editar nome',
  yourName: 'Seu nome',
  accounts: 'Contas',
  mainAccount: 'Principal',
  badges: { main: 'Principal' },
  version: (version) => `v${version}`,
  logs: (file) => `Registro: ${file}`,
  openAccount: (name) => `Abrir ${name}`,
  openKey: (key) => `Aperte ${key} para abrir`,
  moveCard: 'Arraste, ou use Alt + setas, para mudar de lugar',
  accountOptions: (name) => `Opções de ${name}`,
  menu: {
    rename: 'Renomear',
    editDetails: 'Editar dados',
    changePhoto: 'Trocar foto',
    removePhoto: 'Voltar para a inicial',
    remove: 'Remover',
    signIn: 'Entrar de novo',
    openAt: 'Abrir em…',
    createShortcut: 'Criar atalho na área de trabalho',
    color: 'Cor do cartão',
    colors: { clay: 'Argila', blue: 'Azul', green: 'Verde', yellow: 'Amarelo', purple: 'Roxo', teal: 'Turquesa' },
    openAtTitle: 'Abrir em',
    openAtPlaces: { chat: 'Nova conversa', code: 'Nova sessão do Code', cowork: 'Nova tarefa do Cowork', usage: 'Uso' },
    close: 'Fechar esta conta',
    closeOff: 'Esta conta não está aberta',
    receiveMemories: 'Receber memórias de…',
    memoriesFrom: 'Receber memórias de',
    instructionsInstead: 'Instruções em vez disso…',
    instructionsFrom: 'Receber instruções de',
    memoriesSignedOut: 'Entre nesta conta primeiro',
    memoriesNoSource: 'Nenhuma outra conta conectada para copiar',
  },
  settings: {
    title: 'Configurações',
    open: 'Configurações (Ctrl+,)',
    back: 'Voltar (Esc)',
    notSaved: 'Não foi possível salvar a configuração. Nada mudou.',
    logsFailed: 'Não foi possível abrir a pasta.',
    appearance: 'Aparência',
    theme: 'Tema',
    themes: { system: 'Sistema', light: 'Claro', warm: 'Escuro quente', graphite: 'Grafite' },
    themeElsewhere: 'Vale para o lado do Claude. O Antigravity tem um visual próprio.',
    language: 'Idioma',
    languages: { system: 'O do Windows', en: 'English', pt: 'Português (Brasil)' },
    privacy: 'Modo privacidade',
    privacyHint: 'Esconde e-mails, fotos, nomes reais e o seu nome na saudação',
    greeting: 'Saudação',
    greetings: { varied: 'Muda ao longo do dia', classic: 'Sempre a clássica' },
    opening: 'Ao abrir uma conta',
    afterOpen: 'Depois de abrir',
    afterOpens: { close: 'Fechar o launcher', stay: 'Deixar o launcher aberto' },
    copyEmail: 'Copiar o e-mail ao entrar na conta',
    copyEmailHint: 'Pelo cartão, pronto para colar na tela de login',
    launcher: 'O launcher',
    atLogin: 'Abrir quando o Windows iniciar',
    logs: 'Registro',
    logsHint: 'O que o launcher fez e quanto tempo levou',
    openLogs: 'Abrir pasta',
    reset: 'Redefinir configurações',
    resetHint: 'Contas, nomes e fotos ficam como estão',
    resetButton: 'Redefinir…',
    resetTitle: 'Redefinir configurações?',
    resetBody: 'Todas as configurações voltam a ser como no início. Suas contas, nomes e fotos ficam como estão.',
    resetConfirm: 'Redefinir',
    otherPc: 'Em outro PC',
    exportCards: 'Exportar contas',
    exportHint: 'Nomes, e-mails, fotos e configurações num arquivo. Sem os logins',
    exportButton: 'Exportar',
    exported: (file) => `Em Downloads: ${file}`,
    exportFailed: 'Não foi possível salvar o arquivo em Downloads.',
    importCards: 'Importar contas',
    importHint: 'Traz as que faltam aqui e usa as configurações do arquivo',
    importButton: 'Escolher arquivo…',
    imported: (cards) => (cards === 0 ? 'Configurações importadas. Todas as contas já estavam aqui'
      : cards === 1 ? 'Configurações e 1 conta importadas' : `Configurações e ${cards} contas importadas`),
    importFailed: 'Não foi possível importar as contas. Nada mudou.',
    notExported: 'Este arquivo não veio de Exportar contas.',
    help: 'Ajuda',
    tour: 'Fazer o tour',
    tourHint: 'Um minuto, todas as partes do launcher',
    tourButton: 'Começar',
    report: 'Relatar um problema',
    reportHint: 'Abre um formulário no GitHub e copia o diagnóstico para colar nele',
    reportButton: 'Abrir',
    reportFailed: 'Não foi possível abrir o navegador.',
    reportNotCopied: 'O diagnóstico não foi copiado: não cole nada no formulário. Tente “Copiar diagnóstico” na tela principal.',
  },
  tour: {
    offerNew: 'Primeira vez aqui?',
    offerUpdated: 'Agora tem um tour.',
    offerLabel: 'Tour',
    start: 'Fazer o tour',
    refuse: 'Agora não',
    later: 'O tour fica em Configurações → Ajuda',
    skip: 'Pular',
    back: 'Voltar',
    next: 'Avançar',
    done: 'Pronto',
    count: (step, of) => `${step} de ${of}`,
    steps: {
      greeting: { title: 'Sua saudação', text: 'Ela muda ao longo do dia. Passe o mouse no seu nome para trocá-lo.' },
      cards: {
        title: 'Suas contas',
        text: 'Clique em um cartão para abrir a conta em uma janela só dela. As teclas de 1 a 9 fazem o mesmo. “Aberta” quer dizer que ela já está em uso.',
      },
      switch: {
        title: 'Claude ou Antigravity',
        text: 'Cada lado tem as suas contas. Trocar de lado não fecha nada.',
      },
      menu: { title: 'Menu do cartão', text: 'Nome, foto, cor, atalho na área de trabalho e tudo o mais sobre aquela conta.' },
      add: {
        title: 'Outra conta',
        text: 'Uma janela vazia do Claude abre para você entrar. Seu Claude principal fecha por um momento e volta.',
      },
      addAntigravity: { title: 'Outra conta', text: 'O novo cartão abre uma janela própria do Antigravity, onde você entra na conta.' },
      settings: { title: 'Configurações', text: 'Temas, idioma, modo privacidade, o que acontece depois de abrir uma conta, e este tour de novo.' },
      corner: { title: 'Novidades', text: 'O que mudou em cada versão. “Copiar diagnóstico” junta o que é preciso para relatar um problema.' },
    },
  },
  comingSoon: 'Disponível em uma próxima versão',
  rename: {
    title: 'Renomear conta',
    save: 'Salvar',
  },
  remove: {
    title: 'Remover conta?',
    body: (name) => `“${name}” sai do launcher e a pasta do perfil dela no Claude é apagada.`,
    confirm: 'Remover',
    runningBody: (name) => `O Claude está aberto com “${name}”. Ele será fechado, a conta sai do launcher e a pasta do perfil `
      + 'dela no Claude é apagada.',
    closeAndRemove: 'Fechar e remover',
  },
  add: {
    title: 'Adicionar conta',
    body: signInBody,
    confirm: 'Continuar',
  },
  signIn: {
    title: (name) => `Entrar em “${name}”`,
    ended: {
      title: (name) => `“${name}” está sem login`,
      body: 'O Claude abriria na tela de entrar, e entrar por ali não funciona para esta conta.',
      open: 'Abrir mesmo assim',
    },
    body: signInBody,
    start: 'Continuar',
    waiting: {
      title: 'Entre na conta pela nova janela do Claude',
      body: 'Uma janela vazia do Claude abriu. Entre nela com a conta deste cartão (e-mail ou Google). '
        + 'O launcher percebe sozinho.',
      emailCopied: ' O e-mail desta conta já está copiado: é só colar lá.',
    },
    starting: {
      title: 'Preparando uma janela de login',
      steps: {
        closing: 'Fechando o Claude…',
        preparing: 'Preparando um perfil limpo…',
        opening: 'Abrindo a janela de login…',
      },
    },
    saving: {
      title: 'Salvando a sessão',
      body: 'Esperando o Claude salvar o login (até uns 45 segundos). Depois, seu Claude principal volta ao lugar.',
    },
    confirm: 'Já entrei',
    checking: (seconds) => `Conferindo… (${seconds} s)`,
    notFound: 'Ainda não há login. Entre na conta pela janela do Claude. Se você já entrou por lá, aperte '
      + '“Entrei, sim” para terminar mesmo assim.',
    finishByHand: 'Entrei, sim',
    notSaved: {
      title: 'O login ainda não foi salvo',
      body: 'O Claude ainda não salvou o login no disco (ele faz isso a cada 30 segundos, mais ou menos). Espere mais um pouco, ou '
        + 'cancele para trazer seu Claude principal de volta.',
      waitLonger: 'Esperar mais',
    },
    failed: {
      title: 'Não foi possível terminar o login',
      body: (stashPath) => (stashPath
        ? `Seu perfil principal do Claude está seguro em:\n${stashPath}\nAbra o launcher de novo para restaurá-lo.`
        : 'Seu perfil principal do Claude já voltou ao lugar. Tente de novo.'),
    },
  },
  recovery: {
    title: 'Um login foi interrompido',
    body: (name) => `O launcher fechou durante o login de “${name}”. Seu perfil principal do Claude foi guardado à parte, `
      + 'não se perdeu. Restaure agora, ou continue o login.',
    restore: 'Restaurar perfil principal',
    continue: 'Continuar o login',
    noRecord: {
      title: 'Seu perfil principal do Claude foi guardado à parte',
      body: (found, record) => 'Um login não terminou, e o launcher não tem um registro dele que dê para usar. Nada foi '
        + 'alterado, e seu perfil principal do Claude está seguro.\n\nPara restaurá-lo, feche o Claude primeiro. '
        + found.map(({ folder, place }) => (place ? `Mova esta pasta:\n${folder}\npara:\n${place}`
          : `Mova esta pasta de volta para onde ela estava:\n${folder}`)).join('\n\n')
        + '\n\nSe já houver uma pasta nesse lugar, mova essa outra antes para outro lugar, como a Área de Trabalho. '
        + 'Não a apague.'
        + (record ? `\n\nDepois, apague este arquivo:\n${record}` : ''),
    },
  },
  shortcutCreated: (name) => `Na sua área de trabalho: “${name}”`,
  cardMoved: (name, place, cards) => `${place} de ${cards}: “${name}”`,
  shortcutFailed: 'Não foi possível criar o atalho',
  errors: {
    gone: {
      title: 'Este cartão não existe mais',
      body: 'O atalho aponta para um cartão que foi removido. Você pode apagar o atalho.',
    },
    notInstalled: {
      title: 'Claude não está instalado',
      body: 'Instale o aplicativo Claude para computador e tente de novo.',
    },
    lookupFailed: {
      title: 'O launcher não achou o Claude a tempo',
      body: 'Tente de novo.',
    },
    launchFailed: {
      title: 'Não foi possível abrir o Claude',
      body: 'Algo deu errado ao iniciar o Claude. Tente de novo.',
    },
    running: {
      title: 'Feche esta conta primeiro',
      body: 'O Claude está aberto com esta conta. Escolha “Fechar esta conta” no menu ⋯ dela e tente de novo.',
    },
    folder: {
      title: 'Não foi possível mexer na pasta do perfil',
      body: 'Nada foi alterado. Feche o Claude desta conta e tente de novo.',
    },
    simulated: {
      title: 'Desligado neste modo de teste',
      body: 'O launcher foi iniciado com --simulate-claude-change, que não salva nada. Adicionar, entrar, '
        + 'remover e fotos estão desligados. Inicie o launcher do jeito normal para usá-los.',
    },
    noProfile: {
      title: 'O login está desligado',
      body: 'O launcher não achou seu perfil principal do Claude com certeza, então não vai mover nada. '
        + 'Abrir suas contas continua funcionando. Abra o Claude uma vez, entre na conta e reinicie o launcher. '
        + 'As pastas conferidas estão em sign-in-check.log, na pasta de dados do launcher.',
    },
    profileInUse: {
      title: 'Sua pasta do Claude está em uso',
      body: 'Um programa que roda de dentro da pasta do seu perfil principal do Claude continua aberto (por exemplo, o Claude Code em um '
        + 'terminal). Nada foi alterado. Feche o programa e tente de novo.',
    },
    pending: {
      title: 'Um login anterior não terminou',
      body: 'Feche e abra o launcher de novo para restaurar antes seu perfil principal do Claude.',
    },
    defaultRunning: {
      title: 'Não foi possível fechar seu Claude principal',
      body: 'Nada foi alterado. Feche o Claude você mesmo e tente de novo.',
    },
    reopened: {
      title: 'O Claude foi aberto de novo',
      body: 'Feche o Claude e tente de novo.',
    },
    noWindow: {
      title: 'O Claude está iniciando em segundo plano',
      body: 'O Claude iniciou, mas a janela ainda não apareceu. Espere alguns segundos e clique no cartão de novo.',
    },
    closeFailed: {
      title: 'Não foi possível fechar esta conta',
      body: 'O Claude continua aberto com esta conta. Tente de novo, ou encerre-o no Gerenciador de Tarefas.',
    },
    disk: {
      title: 'Pouco espaço em disco',
      body: 'Libere pelo menos 500 MB na unidade do sistema e tente de novo.',
    },
    notSignedIn: {
      title: 'Esta conta está sem login',
      body: 'Escolha outra conta para copiar as memórias.',
    },
  },
  ok: 'OK',
  cancel: 'Cancelar',
  addAccount: 'Adicionar conta',
  apps: { label: 'Aplicativo', claude: 'Claude', antigravity: 'Antigravity' },
  antigravity: {
    addAccount: 'Adicionar conta Google',
    addTitle: 'Adicionar conta Google',
    addBody: 'O Antigravity abre sem conta, em uma janela própria. Entre por lá e confira o e-mail: o navegador pode '
      + 'oferecer outra conta Google primeiro.',
    addConfirm: 'Adicionar e abrir',
    addFailed: { title: 'Não foi possível adicionar a conta', body: 'Nada foi alterado. Tente de novo.' },
    editBody: 'Digite os dados desta conta Google. O launcher não os lê do Antigravity.',
  },
  signInOff: 'Adicionar contas está desligado: o perfil principal do Claude não foi encontrado.',
  simulatedOff: 'Desligado: o launcher foi iniciado com --simulate-claude-change (um modo de teste que não salva nada).',
  status: {
    running: 'Aberta',
    runningSignedOut: 'Aberta · Sem login',
    hidden: 'Aberta (sem janela)',
    checking: 'Conferindo…',
    signedOut: 'Sem login',
  },
  showHidden: 'O Claude está aberto sem janela. Clique para mostrá-la.',
  openedAgo: (past) => (past ? ago.format(-past[0], past[1]) : 'agora mesmo'),
  lastOpened: (when) => `Aberta pela última vez: ${when.toLocaleString('pt-BR', { dateStyle: 'medium', timeStyle: 'short' })}`,
  details: {
    editTitle: (name) => `Dados de “${name}”`,
    editBody: 'Digite como aparecem no Claude (Configurações → Conta). O launcher não os lê do Claude.',
    cardName: 'Nome do cartão',
    email: 'E-mail',
    realName: 'Nome da conta (opcional)',
    save: 'Salvar',
    nameMissing: 'Digite um nome para o cartão.',
    emailUsed: (name) => `“${name}” já usa este e-mail.`,
    errors: {
      emailMissing: 'Digite o e-mail desta conta do Claude.',
      emailInvalid: 'Isto não parece um endereço de e-mail.',
    },
  },
  memories: {
    warning: {
      title: 'Receber memórias?',
      body: (source, target) => `Você vai copiar as memórias de “${source}” e importá-las em “${target}”.\n\n`
        + `• Elas se somam às memórias que “${target}” já tem; nada é substituído.\n`
        + '• Podem repetir ou contradizer o que ela já lembra.\n'
        + '• Importar memórias é um recurso experimental do Claude.\n'
        + '• Em contas de trabalho, confira as regras da sua organização antes de levar memórias de uma conta para outra.',
      proceed: 'Prosseguir',
    },
    openClaude: 'Abrir o Claude',
    copy: {
      title: (source) => `Passo 1 de 2 · Copiar de “${source}”`,
      body: (source) => `Abra “${source}” no Claude quando quiser e depois:`,
      steps: [
        'Configurações → Seu Claude → Memória (“Abrir o Claude” leva lá)',
        'Exporte a memória e salve o .zip em Downloads',
        'Ele entra aqui sozinho: marque os arquivos que quer levar. Salvou em outro lugar? Solte o .zip aqui embaixo',
      ],
      opening: 'Abrindo o Claude…',
      placeholder: 'Solte aqui o .zip exportado, ou cole as memórias (um arquivo .txt ou .md também serve)',
      chooseFile: 'Escolher um arquivo…',
      reading: 'Lendo o .zip…',
      fromZip: (files, hasProjects) => (hasProjects
        ? 'projects/ começa desmarcada: as memórias de projetos iriam para a memória geral da outra conta.'
        : `${files} ${files === 1 ? 'arquivo' : 'arquivos'} de memória no .zip; a caixa mostra os marcados.`),
      topLevel: 'Fora de pastas',
      total: (checked, files, chars, parts) => `${checked} de ${files} arquivos · ${chars} caracteres`
        + (parts > 1 ? ` · acima de ${MEMORY_LIMIT}: importados em ${parts} partes` : ''),
      tip: 'Dica: se Export não aparecer, peça ao Claude “Escreva todas as minhas memórias, palavra por palavra.” e cole a resposta.',
      next: 'Avançar',
    },
    import: {
      title: (target) => `Passo 2 de 2 · Importar em “${target}”`,
      body: (target) => `As memórias estão na área de transferência. Abra “${target}” no Claude quando quiser e depois:`,
      steps: [
        'Configurações → Seu Claude → Memória → Importar (“Abrir o Claude” leva à página)',
        'Pule o texto para o outro provedor: cole as memórias (Ctrl+V) e confirme',
        'Leia as entradas novas lá e apague as repetidas',
      ],
      partsBody: (target, parts, limit) => `As memórias estão em ${parts} partes (arquivos inteiros, cada uma com menos de ${limit} `
        + `caracteres). Abra “${target}” no Claude e importe uma de cada vez:`,
      partOnClipboard: (part, parts) => `A parte ${part} de ${parts} está na área de transferência.`,
      copyAgain: 'Copiar de novo',
      copyPart: 'Copiar parte',
      nextPart: 'Próxima parte',
      copied: 'As memórias estão de novo na área de transferência.',
      partCopied: (part, parts) => `A parte ${part} de ${parts} está de novo na área de transferência.`,
      splitSmaller: 'O Claude disse que é longo demais? Divida em partes menores',
      splitUpdated: (parts, limit, skipped) => (skipped > 0
        ? `O resto (a partir da parte que o Claude recusou) agora está em ${parts} partes menores`
        : `Dividido em ${parts} partes menores`) + ` (cada uma com menos de ${limit} caracteres). A parte 1 está na área de transferência.`,
      tooManyParts: (max) => `Dividir mais precisaria de mais de ${max} partes. `
        + 'Cancele e desmarque alguns arquivos no passo 1.',
      done: 'Pronto',
    },
    errors: {
      empty: 'Cole as memórias primeiro, ou solte o .zip exportado.',
    },
    moreThan: (chars) => `mais de ${chars}`,
    pastedTooLong: (chars) => `Este texto tem ${chars} caracteres, acima do limite de ${MEMORY_LIMIT}. `
      + 'Nada foi cortado: solte o .zip exportado no lugar dele (ele é importado em partes, por arquivos inteiros), ou encurte o texto.',
    noneChecked: 'Marque pelo menos um arquivo.',
    fileTooLong: (path, chars, limit = MEMORY_LIMIT) => `“${path}” sozinho tem ${chars} caracteres, `
      + `acima do limite de ${limit}, e um arquivo nunca é cortado. Desmarque-o, ou peça antes ao Claude para encurtar essa memória.`,
    splitFileTooLong: (path, chars, limit) => `“${path}” sozinho tem ${chars} caracteres, `
      + `acima do limite de ${limit}, e um arquivo nunca é cortado. Encurte essa memória no Claude, ou cancele e `
      + 'desmarque-o no passo 1.',
    zipErrors: {
      broken: 'Não foi possível ler este .zip. Exporte de novo pelo Claude, ou cole as memórias.',
      tooBig: 'Este .zip tem mais de 2 MB de texto de memória (ou passa de 20 MB): não parece uma exportação de memórias.',
      tooManyEntries: 'Este .zip tem mais de 500 arquivos: não parece uma exportação de memórias.',
      noMemories: 'Este .zip não tem arquivos .md de memória.',
      unsupported: 'Este .zip usa um formato que o launcher não consegue ler (criptografado ou Zip64). Cole as memórias no lugar dele.',
    },
    fileType: 'Use o .zip exportado, ou um arquivo .txt ou .md.',
  },
  instructions: {
    warning: {
      title: 'Receber instruções?',
      body: (source, target) => `Você vai copiar as instruções de “${source}”, as que o Claude segue em todas as conversas, `
        + `e colar em “${target}”.\n\n`
        + `• Cada conta tem uma caixa só de instruções. Você escolhe lá: depois das que “${target}” já tem, ou no lugar delas.\n`
        + '• Em contas de trabalho, confira as regras da sua organização antes de levar instruções de uma conta para outra.',
    },
    copy: {
      steps: [
        'Configurações → Seu Claude → Instruções (“Abrir o Claude” leva lá)',
        'Clique na caixa, selecione tudo (Ctrl+A) e copie (Ctrl+C)',
        'Cole aqui embaixo (Ctrl+V)',
      ],
      placeholder: 'Cole as instruções aqui',
    },
    import: {
      title: (target) => `Passo 2 de 2 · Colar em “${target}”`,
      body: (target) => `As instruções estão na área de transferência. Abra “${target}” no Claude quando quiser e depois:`,
      steps: [
        'Configurações → Seu Claude → Instruções (“Abrir o Claude” leva lá)',
        'Cole (Ctrl+V) depois do que já está lá, ou selecione tudo antes (Ctrl+A) para substituir',
        'Salve, se o Claude mostrar um botão para isso',
      ],
      copied: 'As instruções estão de novo na área de transferência.',
    },
    empty: 'Cole as instruções primeiro.',
    tooLong: (chars) => `Este texto tem ${chars} caracteres, acima do limite de ${MEMORY_LIMIT}. Nada foi cortado: encurte o texto.`,
  },
  update: {
    title: (version) => `A versão ${version} está disponível. Instalar agora?`,
    updatingTitle: (version) => `Atualizando para a ${version}`,
    body: 'O launcher fecha, instala a nova versão e abre de novo sozinho.',
    releaseNotes: 'O que mudou, no GitHub',
    later: 'Depois',
    install: 'Instalar',
    tryAgain: 'Tentar de novo',
    downloading: (percent) => `Baixando… ${percent}%`,
    installing: 'Instalando… o launcher abre de novo em alguns segundos.',
    busy: 'Termine antes o login ou a importação de memórias, depois escolha Instalar de novo.',
    failedTitle: (version) => `Não foi possível atualizar para a versão ${version}`,
    failed: 'Não foi possível baixar ou instalar a atualização. Nada foi alterado.',
    releases: 'Baixar pela página de versões',
    close: 'Fechar',
    link: (version) => `Atualizar para a ${version}`,
    finishing: 'Terminando a atualização…',
    finishingDetail: 'O launcher abre de novo sozinho em alguns segundos.',
    ok: 'OK',
  },
  whatsNew: {
    link: 'Novidades',
    title: (version) => `Novidades da ${version}`,
    historyTitle: 'Histórico de versões',
    current: 'Atual',
    new: 'Nova',
    beta: 'Beta',
    showDetails: 'Mostrar detalhes',
    hideDetails: 'Esconder detalhes',
    empty: 'O histórico de versões não está disponível neste pacote.',
    releaseNotes: 'O que mudou, no GitHub',
    repo: 'Página no GitHub',
    close: 'Fechar',
  },
  selfCheck: {
    notice: 'Uma atualização do Claude mudou alguma coisa',
    detail: 'Abrir contas continua funcionando. Alguns avisos de “Sem login” podem não aparecer até o launcher ser atualizado. '
      + 'Copiar diagnóstico (embaixo, à direita) traz os detalhes.',
  },
  diagnostics: {
    link: 'Copiar diagnóstico',
    copied: 'Copiado',
    failed: 'Não foi possível copiar',
  },
  photo: {
    failed: {
      title: 'Não foi possível usar esta imagem',
      body: 'Escolha uma imagem PNG, JPG ou WebP.',
    },
  },
};
