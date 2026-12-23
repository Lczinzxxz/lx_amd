using System;
using System.Globalization;
using System.IO;
using System.IO.Compression;
using System.Net;
using System.Net.Cache;
using System.Reflection;
using System.Runtime.Serialization;
using System.Runtime.Serialization.Json;
using System.Security.Cryptography;
using System.Text;
using System.Text.RegularExpressions;

internal sealed class AtualizacaoPortavel
{
    private const string Identificador = "lx_amd/release/1";
    private const string Repositorio = "https://github.com/lxferramentas/lx_amd";
    private const string Canal = "https://raw.githubusercontent.com/lxferramentas/lx_amd/main/atualizacao.txt";
    private const string PaginaDeLancamentos = "https://api.github.com/repos/lxferramentas/lx_amd/releases?per_page=12";
    private const string MarcadorEstavel = "edicao-portavel.txt";
    private const long TamanhoMaximo = 256L * 1024 * 1024;
    private static readonly Version VersaoAnterior = new Version(0, 1, 0, 1);
    private static readonly Encoding Utf8 = new UTF8Encoding(false, true);
    private readonly string raiz;
    private readonly string versoes;
    private readonly Version embutida;

    private string Estado { get { return Path.Combine(raiz, "versao-ativa.txt"); } }
    private string UltimaConsulta { get { return Path.Combine(raiz, "ultima-consulta.txt"); } }

    private sealed class Selecao
    {
        internal Version Atual;
        internal Version Anterior;
        internal bool Pausada;
    }

    private sealed class Lancamento
    {
        internal Version Versao;
        internal long Tamanho;
        internal string Hash;
    }

    [DataContract]
    private sealed class ReleasePublica
    {
        [DataMember(Name = "tag_name")]
        public string Tag { get; set; }

        [DataMember(Name = "draft")]
        public bool Rascunho { get; set; }
    }

    internal AtualizacaoPortavel(string pasta, Version versaoEmbutida)
    {
        raiz = Path.GetFullPath(pasta);
        versoes = Path.Combine(raiz, "versoes");
        embutida = versaoEmbutida;
    }

    internal void ExtrairVersaoEmbutida(Stream pacote)
    {
        if (EstaPronta(embutida) && EdicaoEstavel(Pasta(embutida)))
            return;
        using (Travar())
        {
            if (!EstaPronta(embutida) || !EdicaoEstavel(Pasta(embutida)))
                Extrair(pacote, embutida, true);
        }
    }

    internal void UsarEmbutida()
    {
        using (Travar())
        {
            var selecao = LerSelecao();
            var anterior = selecao.Atual == embutida ? selecao.Anterior : selecao.Atual;
            GravarSelecao(embutida, anterior, false);
        }
    }

    internal string PastaAtiva()
    {
        return Pasta(LerSelecao().Atual);
    }

    internal bool PodeVerificar()
    {
        return !LerSelecao().Pausada && DateTime.UtcNow - File.GetLastWriteTimeUtc(UltimaConsulta) >= TimeSpan.FromHours(2);
    }

    internal string Verificar(bool manual, Action<int, string> progresso = null)
    {
        using (Travar())
        {
            var selecao = LerSelecao();
            if (!manual && !PodeVerificar())
                return "A consulta automática está em espera.";

            ServicePointManager.SecurityProtocol = SecurityProtocolType.Tls12;
            if (progresso != null)
                progresso(-1, "Consultando o canal assinado…");
            Lancamento lancamento;
            try
            {
                using (var resposta = Obter(new Uri(Canal)))
                using (var conteudo = resposta.GetResponseStream())
                using (var manifesto = new MemoryStream())
                {
                    Copiar(conteudo, manifesto, 4096);
                    lancamento = LerManifesto(manifesto.ToArray());
                }
            }
            catch (WebException falha)
            {
                using (var resposta = falha.Response as HttpWebResponse)
                {
                    if (resposta != null && resposta.StatusCode == HttpStatusCode.NotFound)
                        throw new IOException("O manifesto do canal de atualização está indisponível no GitHub.", falha);
                }
                throw;
            }

            if (lancamento.Versao <= selecao.Atual)
            {
                if (manual && selecao.Pausada)
                    GravarSelecao(selecao.Atual, selecao.Anterior, false);
                RegistrarConsulta();
                var publica = manual ? ConsultarLancamentoPublico() : null;
                var resumo = "Instalada " + selecao.Atual + " · Canal automático " + lancamento.Versao + ".";
                if (publica != null && publica > selecao.Atual)
                    resumo += " A versão " + publica + " está em Lançamentos para instalação manual.";
                else if (publica != null && publica == selecao.Atual)
                    resumo += " A versão instalada é a mais recente publicada.";
                return resumo;
            }

            string temporario = Path.Combine(versoes, ".baixando-" + Guid.NewGuid().ToString("N") + ".zip");
            try
            {
                using (var arquivo = new FileStream(temporario, FileMode.CreateNew, FileAccess.ReadWrite, FileShare.None))
                {
                    // Conexões que oscilam derrubavam o download de ~200 MB sem nova chance:
                    // até três tentativas, recomeçando o arquivo (o tamanho e o SHA-256 seguem valendo).
                    for (int tentativa = 1; ; tentativa++)
                    {
                        try
                        {
                            arquivo.SetLength(0);
                            arquivo.Position = 0;
                            using (var resposta = ObterPacote(lancamento.Versao))
                            using (var conteudo = resposta.GetResponseStream())
                                Copiar(conteudo, arquivo, lancamento.Tamanho, progresso);
                            break;
                        }
                        catch (WebException)
                        {
                            if (tentativa >= 3) throw;
                        }
                        catch (IOException)
                        {
                            if (tentativa >= 3) throw;
                        }
                        System.Threading.Thread.Sleep(2000 * tentativa);
                    }
                    arquivo.Position = 0;
                    if (progresso != null)
                        progresso(100, "Validando e instalando a versão " + lancamento.Versao + "…");
                    var mensagem = Instalar(lancamento, arquivo, selecao);
                    RegistrarConsulta();
                    return mensagem;
                }
            }
            finally { File.Delete(temporario); }
        }
    }

    private void RegistrarConsulta()
    {
        File.WriteAllText(UltimaConsulta, DateTime.UtcNow.ToString("O", CultureInfo.InvariantCulture));
    }

    private static Version ConsultarLancamentoPublico()
    {
        try
        {
            using (var resposta = Obter(new Uri(PaginaDeLancamentos)))
            using (var conteudo = resposta.GetResponseStream())
            using (var json = new MemoryStream())
            {
                Copiar(conteudo, json, 768 * 1024);
                json.Position = 0;
                var releases = (ReleasePublica[])new DataContractJsonSerializer(typeof(ReleasePublica[])).ReadObject(json);
                Version ultima = null;
                foreach (var release in releases)
                {
                    if (release == null || release.Rascunho || release.Tag == null)
                        continue;
                    Version versao;
                    if (LerTagPublica(release.Tag, out versao) && (ultima == null || versao > ultima))
                        ultima = versao;
                }
                return ultima;
            }
        }
        catch (WebException) { return null; }
        catch (IOException) { return null; }
        catch (InvalidDataException) { return null; }
        catch (SerializationException) { return null; }
        catch (System.Xml.XmlException) { return null; }
    }

    internal string InstalarArquivo(string manifesto, string pacote)
    {
        using (Travar())
        using (var arquivo = File.OpenRead(pacote))
        {
            if (new FileInfo(manifesto).Length > 4096)
                throw new InvalidDataException("O manifesto excede o limite esperado.");
            return Instalar(LerManifesto(File.ReadAllBytes(manifesto)), arquivo, LerSelecao());
        }
    }

    internal string Voltar()
    {
        using (Travar())
        {
            var selecao = LerSelecao();
            if (!EstaPronta(selecao.Anterior))
                return "Versão anterior indisponível nesta pasta.";
            GravarSelecao(selecao.Anterior, selecao.Atual, true);
            return "Versão selecionada. Abra o lx_amd novamente para usá-la. A atualização automática está pausada.";
        }
    }

    private FileStream Travar()
    {
        Directory.CreateDirectory(versoes);
        return new FileStream(Path.Combine(raiz, "atualizacao.lock"), FileMode.OpenOrCreate, FileAccess.Write, FileShare.None);
    }

    private string Instalar(Lancamento lancamento, Stream pacote, Selecao selecao)
    {
        if (lancamento.Versao <= selecao.Atual)
            return "Você já está na versão mais recente.";
        if (pacote.Length != lancamento.Tamanho)
            throw new InvalidDataException("O tamanho do pacote difere do manifesto assinado.");
        using (var sha = SHA256.Create())
        {
            string hash = BitConverter.ToString(sha.ComputeHash(pacote)).Replace("-", "");
            if (!String.Equals(hash, lancamento.Hash, StringComparison.Ordinal))
                throw new InvalidDataException("O SHA-256 do pacote difere do manifesto assinado.");
        }
        pacote.Position = 0;
        if (!EstaPronta(lancamento.Versao))
            Extrair(pacote, lancamento.Versao);
        GravarSelecao(lancamento.Versao, selecao.Atual, false);
        return "Atualização instalada. Abra o lx_amd novamente para usar a versão " + lancamento.Versao + ".";
    }

    private static Lancamento LerManifesto(byte[] manifesto)
    {
        string[] linhas = Utf8.GetString(manifesto).Split('\n');
        long tamanho;
        Version versao;
        if (linhas.Length != 6 || linhas[0] != Identificador || linhas[5] != "" ||
            !LerVersao(linhas[1], out versao) ||
            !Int64.TryParse(linhas[2], NumberStyles.None, CultureInfo.InvariantCulture, out tamanho) ||
            tamanho <= 0 || tamanho > TamanhoMaximo || !Regex.IsMatch(linhas[3], "\\A[0-9A-F]{64}\\z"))
            throw new InvalidDataException("Formato inválido no manifesto da atualização.");

        byte[] dados = Utf8.GetBytes(String.Join("\n", linhas, 0, 4) + "\n");
        byte[] assinatura = Convert.FromBase64String(linhas[4]);
        using (var chave = Assembly.GetExecutingAssembly().GetManifestResourceStream("lx_amd.public-key.xml"))
        using (var leitor = new StreamReader(chave))
        using (var rsa = new RSACryptoServiceProvider(new CspParameters(24)))
        {
            rsa.PersistKeyInCsp = false;
            rsa.FromXmlString(leitor.ReadToEnd());
            if (!rsa.VerifyData(dados, "SHA256", assinatura))
                throw new InvalidDataException("Assinatura inválida no manifesto da atualização.");
        }
        return new Lancamento { Versao = versao, Tamanho = tamanho, Hash = linhas[3] };
    }

    private static bool LerVersao(string linha, out Version versao)
    {
        versao = null;
        return Regex.IsMatch(linha, "\\A[0-9]{1,4}(\\.[0-9]{1,4}){3}\\z") &&
            Version.TryParse(linha, out versao) && versao.ToString() == linha;
    }

    private Selecao LerSelecao()
    {
        string[] linhas = File.Exists(Estado) ? File.ReadAllLines(Estado) : new string[0];
        var selecao = new Selecao { Atual = embutida };
        if (EstaPronta(VersaoAnterior))
            selecao.Anterior = VersaoAnterior;

        Version anterior;
        Version atual;
        if (linhas.Length != 3 || !LerVersao(linhas[0], out atual) || !EstaPronta(atual))
            return selecao;
        if (LerVersao(linhas[1], out anterior) && EstaPronta(anterior) && anterior != atual)
            selecao.Anterior = anterior;
        selecao.Pausada = linhas[2] == "pausada";
        if (selecao.Pausada || atual >= embutida)
            selecao.Atual = atual;
        else
            selecao.Anterior = atual;
        return selecao;
    }

    private void GravarSelecao(Version atual, Version anterior, bool pausada)
    {
        string temporario = Path.Combine(raiz, ".selecao-" + Guid.NewGuid().ToString("N"));
        try
        {
            File.WriteAllLines(temporario, new[] { atual.ToString(), Convert.ToString(anterior), pausada ? "pausada" : "ativa" }, Utf8);
            if (File.Exists(Estado))
                File.Replace(temporario, Estado, null);
            else
                File.Move(temporario, Estado);
        }
        finally { File.Delete(temporario); }
    }

    private string Pasta(Version versao)
    {
        return versao == VersaoAnterior ? raiz : Path.Combine(versoes, versao.ToString());
    }

    private bool EstaPronta(Version versao)
    {
        if (versao == null)
            return false;
        string marcador = versao == VersaoAnterior ? "preview-1-publica" : versao.ToString();
        return Pronta(Pasta(versao), marcador);
    }

    private static bool Pronta(string pasta, string versao)
    {
        string marcador = Path.Combine(pasta, "versao-portavel.txt");
        string motor = versao == "preview-1-publica" ? "dados" : "";
        return File.Exists(marcador) && File.ReadAllText(marcador).Trim() == versao &&
            File.Exists(Path.Combine(pasta, "Abrir-lx_amd.cmd")) &&
            File.Exists(Path.Combine(pasta, "LEIA-ME.md")) &&
            File.Exists(Path.Combine(pasta, "launcher", "lx_amd.ps1")) &&
            File.Exists(Path.Combine(pasta, motor, "motores", "amd-qualidade", "lx_amd.exe"));
    }

    private static bool EdicaoEstavel(string pasta)
    {
        string marker = Path.Combine(pasta, MarcadorEstavel);
        return File.Exists(marker) && File.ReadAllText(marker).Trim() == "estavel/1";
    }

    private void Extrair(Stream pacote, Version versao, bool exigirEstavel = false)
    {
        string destino = Pasta(versao);
        // Stage beside versoes to avoid making the extracted paths longer than the installation.
        string temporario = Path.Combine(raiz, ".lx-" + Path.GetRandomFileName());
        if (Directory.Exists(temporario) || File.Exists(temporario))
            throw new IOException("A pasta temporária de instalação já existe. Tente novamente.");
        Directory.CreateDirectory(versoes);
        try
        {
            using (var zip = new ZipArchive(pacote, ZipArchiveMode.Read, true))
                zip.ExtractToDirectory(temporario);
            if (!Pronta(temporario, versao.ToString()) || (exigirEstavel && !EdicaoEstavel(temporario)))
                throw new InvalidDataException("O conteúdo do pacote portátil está incompleto.");
            if (exigirEstavel && EstaPronta(versao) && !EdicaoEstavel(destino))
            {
                string backup = Path.Combine(versoes, ".previa-" + versao + "-" + Path.GetRandomFileName());
                Directory.Move(destino, backup);
                try { Directory.Move(temporario, destino); }
                catch
                {
                    Directory.Move(backup, destino);
                    throw;
                }
            }
            else
            {
                try { Directory.Move(temporario, destino); }
                catch (IOException)
                {
                    if (!EstaPronta(versao) || (exigirEstavel && !EdicaoEstavel(destino)))
                        throw;
                }
            }
        }
        finally
        {
            if (Directory.Exists(temporario))
                Directory.Delete(temporario, true);
        }
    }

    private static bool LerTagPublica(string tag, out Version versao)
    {
        string numero = tag.StartsWith("v", StringComparison.Ordinal) ? tag.Substring(1) : tag;
        if (LerVersao(numero, out versao))
            return true;
        var previa = Regex.Match(tag, "\\Av([0-9]{1,4}\\.[0-9]{1,4}\\.[0-9]{1,4})-preview\\.([0-9]{1,4})\\z");
        return previa.Success && LerVersao(previa.Groups[1].Value + "." + previa.Groups[2].Value, out versao);
    }

    private static HttpWebResponse ObterPacote(Version versao)
    {
        string pasta = Repositorio + "/releases/download/";
        try { return Obter(new Uri(pasta + versao + "/lx_amd-atualizacao.zip")); }
        catch (WebException erro)
        {
            using (var resposta = erro.Response as HttpWebResponse)
            {
                if (resposta == null || resposta.StatusCode != HttpStatusCode.NotFound)
                    throw;
            }
        }
        string tagLegada = "v" + versao.ToString(3) + "-preview." + versao.Revision.ToString(CultureInfo.InvariantCulture);
        return Obter(new Uri(pasta + tagLegada + "/lx_amd-atualizacao.zip"));
    }

    private static HttpWebResponse Obter(Uri endereco)
    {
        for (int i = 0; i < 5; i++)
        {
            if (endereco.Scheme != "https" || !endereco.IsDefaultPort || endereco.UserInfo.Length != 0 ||
                (endereco.Host != "raw.githubusercontent.com" && endereco.Host != "github.com" &&
                 endereco.Host != "api.github.com" &&
                 endereco.Host != "release-assets.githubusercontent.com" && endereco.Host != "objects.githubusercontent.com"))
                throw new InvalidDataException("Origem inválida para a atualização.");
            var requisicao = (HttpWebRequest)WebRequest.Create(endereco);
            requisicao.UserAgent = "lx_amd";
            requisicao.CachePolicy = new RequestCachePolicy(RequestCacheLevel.NoCacheNoStore);
            requisicao.AllowAutoRedirect = false;
            requisicao.Timeout = 20000;
            requisicao.ReadWriteTimeout = 30000;
            var resposta = (HttpWebResponse)requisicao.GetResponse();
            if (resposta.StatusCode == HttpStatusCode.OK)
                return resposta;
            using (resposta)
            {
                string redirecionamento = resposta.Headers["Location"];
                if ((int)resposta.StatusCode < 300 || (int)resposta.StatusCode >= 400 ||
                    !Uri.TryCreate(endereco, redirecionamento, out endereco))
                    throw new IOException("O servidor recusou a atualização.");
            }
        }
        throw new IOException("O servidor redirecionou a atualização vezes demais.");
    }

    private static void Copiar(Stream origem, Stream destino, long limite, Action<int, string> progresso = null)
    {
        byte[] bloco = new byte[64 * 1024];
        long total = 0;
        int ultimo = -1;
        int lidos;
        while ((lidos = origem.Read(bloco, 0, bloco.Length)) > 0)
        {
            total += lidos;
            if (total > limite)
                throw new InvalidDataException("O download excede o tamanho esperado.");
            destino.Write(bloco, 0, lidos);
            if (progresso != null)
            {
                int percentual = (int)(total * 100 / limite);
                if (percentual != ultimo)
                    progresso(percentual, "Baixando a atualização assinada…");
                ultimo = percentual;
            }
        }
    }
}
