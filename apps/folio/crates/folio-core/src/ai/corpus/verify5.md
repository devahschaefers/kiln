Formulas from papers, outside the first corpus (VERIFY-CLEAN5's own) [p. {page}].

Transformer:

$$ MultiHead(Q, K, V) = Concat(head_1, \dots, head_h)W^O \text{ where } head_i = Attention(QW_i^Q, KW_i^K, VW_i^V) $$

PPO:

$$ L^{CLIP}(\theta) = \hat{\mathbb{E}}_t\left[\min\left(r_t(\theta)\hat{A}_t, \operatorname{clip}(r_t(\theta), 1-\epsilon, 1+\epsilon)\hat{A}_t\right)\right] $$

DDPM:

$$ \mathcal{L}_{\text{simple}}(\theta) = \mathbb{E}_{t, x_0, \epsilon}\left[\left\| \epsilon - \epsilon_\theta\left(\sqrt{\bar\alpha_t}\, x_0 + \sqrt{1-\bar\alpha_t}\,\epsilon, t\right)\right\|^2\right] $$

GAN:

$$ \min_G \max_D V(D, G) = \mathbb{E}_{x\sim p_{data}(x)}[\log D(x)] + \mathbb{E}_{z\sim p_z(z)}[\log(1 - D(G(z)))] $$

Lorenz:

$$
\begin{aligned} \dot{x} &= \sigma(y - x) \\ \dot{y} &= x(\rho - z) - y \\ \dot{z} &= xy - \beta z \end{aligned}
$$

ReLU, cases with and without text:

$$ ReLU(x) = \begin{cases} x & x > 0 \\ 0 & otherwise \end{cases}, \qquad f(x) = \begin{cases} x^2 & \text{if } x \ge 0 \\ -x & \text{otherwise} \end{cases} $$

Rotation and inverse:

$$ R(\theta) = \begin{pmatrix} \cos\theta & -\sin\theta \\ \sin\theta & \cos\theta \end{pmatrix}, \quad \begin{bmatrix} a & b \\ c & d \end{bmatrix}^{-1} = \frac{1}{ad - bc}\begin{bmatrix} d & -b \\ -c & a \end{bmatrix} $$

Christoffel:

$$ \Gamma^a_{bc} = \frac{1}{2} g^{ad}\left(\partial_b g_{dc} + \partial_c g_{bd} - \partial_d g_{bc}\right) $$

Schrödinger:

$$ i\hbar\frac{\partial}{\partial t}\Psi = \hat{H}\Psi, \quad \hat{H} = -\frac{\hbar^2}{2m}\nabla^2 + V(\mathbf{r}) $$

Maxwell:

$$ \nabla \cdot \mathbf{E} = \frac{\rho}{\varepsilon_0}, \quad \nabla \times \mathbf{B} = \mu_0\mathbf{J} + \mu_0\varepsilon_0\frac{\partial \mathbf{E}}{\partial t} $$

Bayes:

$$ p(\theta \mid \mathcal{D}) = \frac{p(\mathcal{D} \mid \theta)\, p(\theta)}{\int p(\mathcal{D} \mid \theta')\, p(\theta')\, d\theta'} $$

Language model:

$$ \operatorname*{arg\,max}_\theta \sum_{t=1}^{T} \log p_\theta(x_t \mid x_{<t}) $$

Planck:

$$ H_0 = 67.4 \pm 0.5\,\mathrm{km\,s^{-1}\,Mpc^{-1}}, \quad T_{eff} = 5772\,\mathrm{K}, \quad N_{eff} = 2.99^{+0.34}_{-0.33} $$

BLEU:

$$ \text{BLEU} = BP \cdot \exp\left(\sum_{n=1}^{N} w_n \log p_n\right) $$

Inline: $\eta$, $\|x\|_2$, $\{x \in \mathbb{R} : x > 0\}$, $Var(X)$, $x_{max}$, $d_{model}$, $O(n \log n)$, $\nabla_\theta \mathcal{L}$, $softmax(z)_i$, $\sigma_8$ and $n = 5$.

Italic products: $abc$, $xyz$, $ijk$, $\alpha\beta\gamma$, $pV = nRT$, $e^{ikx}$, $\epsilon_{ijk}$, $A = PDP^{-1}$.

$$ \psi(x) = A e^{ikx} + B e^{-ikx} $$
$$ (\mathbf{a}\times\mathbf{b})_i = \epsilon_{ijk} a_j b_k $$
$$ R_{abcd} = -R_{bacd}, \quad \sigma_{ij} = C_{ijkl}\varepsilon_{kl} $$
$$ A = PDP^{-1} = LDL^\top, \quad V = abc, \quad dV = dxdydz $$
$$ \sum_{ijk} T_{ijk} u_i v_j w_k = \det(ABC) $$

Words apart by spaces:

$$ Net Income = Revenue - Total Expenses $$
$$ tokens per second = \frac{batch \cdot seq}{time} $$
$$ Learning Rate = 3 \times 10^{-4} $$

Prose and prices stay text: a sentence between stray dollars, $$ like this one, which is not a formula $$, and prices: $5 and $10, $5M to $10M, $3.50, $4.25 and $10, three dollars $$$ alone, and From $$20 to $$30.

Done.
